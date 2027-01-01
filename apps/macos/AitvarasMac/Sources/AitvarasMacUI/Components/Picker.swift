import AitvarasTokens
import AppKit
import SwiftUI

/// A chip that opens a picker above it: the composer's Device, Model and
/// Mode (composer.md, "Pickers"). All three look and behave the same.
struct ChipPicker<Panel: View>: View {
    let chip: Chip
    /// What's inside; the closure closes the picker.
    @ViewBuilder let panel: (@escaping () -> Void) -> Panel
    @State private var open = false

    var body: some View {
        Button { open.toggle() } label: { chip }
            .buttonStyle(.plain)
            .popover(isPresented: $open, arrowEdge: .top) {
                panel { open = false }
                    .pickerSurface()
            }
    }
}

extension View {
    /// A picker's panel: glass, tighter than a page.
    func pickerSurface() -> some View {
        environment(\.nestedRadius, PickerMetrics.rowRadius)
            .foregroundStyle(AitvarasTokens.Color.Text.primary)
            .font(.aitvaras(.body))
            .padding(PickerMetrics.inset)
            .fixedSize()
            .presentationBackground { PickerBackdrop() }
    }

    /// The figures behind the context pill and the usage capsule, on the
    /// pickers' surface.
    func figuresPanel() -> some View {
        padding(AitvarasTokens.Space.lg)
            .frame(width: PickerMetrics.width)
            .presentationBackground { PickerBackdrop() }
    }
}

/// The glass tint over a blur of what is behind. Offscreen, where nothing
/// blurs, the card surface.
struct PickerBackdrop: View {
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        if offscreen {
            AitvarasTokens.Color.Surface.card
        } else {
            AitvarasTokens.Color.Surface.glass.background { PopoverBlur() }
        }
    }
}

/// The system's popover blur of what is behind the window. Always active:
/// it doesn't turn gray when the main window isn't key.
private struct PopoverBlur: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .popover
        view.blendingMode = .behindWindow
        view.state = .active
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}

enum PickerMetrics {
    static let inset = AitvarasTokens.Space.s
    /// The system popover's corner radius, measured: it can't be set or read.
    static let panelRadius: CGFloat = 20
    /// Concentric with it inside the padding: 14 pt, which makes a row a
    /// capsule, like the icons in the folded sidebar's bar.
    static let rowRadius = panelRadius - inset
    /// Between two rows, so two fills never touch.
    static let gap = AitvarasTokens.Space.xxs
    static let mark = AitvarasTokens.Icon.frameMd
    static let minWidth: CGFloat = 168
    /// The usage and context figures.
    static let width: CGFloat = 232
}

/// The icon in front of a choice. Quiet: the chosen row is marked by its
/// fill and checkmark, not by color here. A risky choice keeps the risk color.
struct PickerMark: View {
    let symbol: String
    var selected = false
    var risk = false

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: AitvarasTokens.Text.body))
            .foregroundStyle(
                risk ? AitvarasTokens.Color.Risk.text
                    : selected ? AitvarasTokens.Color.Text.primary : AitvarasTokens.Color.Text.secondary)
            .frame(width: PickerMetrics.mark)
            .accessibilityHidden(true)
    }
}

/// The small heading over a list of choices.
struct PickerTitle: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.aitvaras(.caption, weight: .medium))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .padding(.horizontal, AitvarasTokens.Space.sm)
            .padding(.vertical, AitvarasTokens.Space.xxs)
            .accessibilityAddTraits(.isHeader)
    }
}

/// One choice on one line: its icon, what it's called, and the checkmark of
/// the chosen one. What more there is to say is its tooltip.
struct PickerRow<Icon: View, Extra: View>: View {
    let title: String
    /// The tooltip, also read by VoiceOver.
    var detail: String?
    /// Always there, under the title.
    var note: String?
    /// `nil`: as wide as the row.
    var noteWidth: CGFloat? = PickerMetrics.width
    /// A long title goes on in the next line.
    var titleLines = 1
    var selected = false
    var risk = false
    /// Reached with the arrow keys.
    var highlighted = false
    /// It opens what is beside it (an agent its models): an arrow instead of
    /// the checkmark.
    var opens = false
    /// At the row's end, before the checkmark: an agent's usage.
    var trailing: AnyView?
    let action: () -> Void
    @ViewBuilder let icon: Icon
    /// Beside the title.
    @ViewBuilder let extra: Extra

    @State private var hovering = false
    @Environment(\.nestedRadius) private var radius
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(action: action) {
            HStack(spacing: AitvarasTokens.Space.s) {
                icon
                VStack(alignment: .leading, spacing: 0) {
                    Text(title)
                        .foregroundStyle(risk ? AitvarasTokens.Color.Risk.text : AitvarasTokens.Color.Text.primary)
                        .lineLimit(titleLines)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: titleLines > 1)
                    if let note {
                        Text(note)
                            .font(.aitvaras(.footnote))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                            .multilineTextAlignment(.leading)
                            .frame(width: noteWidth, alignment: .leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, note == nil ? 0 : AitvarasTokens.Space.xs)
                extra
                Spacer(minLength: AitvarasTokens.Space.sm)
                if let trailing { trailing }
                Image(systemName: opens ? "chevron.right" : "checkmark")
                    .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold))
                    .foregroundStyle(opens ? AitvarasTokens.Color.Text.secondary : AitvarasTokens.Color.Text.primary)
                    .opacity(opens || selected ? 1 : 0)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, AitvarasTokens.Space.sm)
            .frame(maxWidth: .infinity, minHeight: AitvarasTokens.Control.heightMd, alignment: .leading)
            // Circular, as the popover's own corners are.
            .background(fill, in: .rect(cornerRadius: radius))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .opacity(enabled ? 1 : 0.45)
        .onHover { hovering = $0 }
        .help(detail ?? "")
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([title, detail, note].compactMap { $0 }.joined(separator: ", "))
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
        .accessibilityAction { action() }
    }

    private var fill: Color {
        if selected { return AitvarasTokens.Color.Surface.selection }
        return enabled && (hovering || highlighted) ? AitvarasTokens.Color.Fill.hover : .clear
    }
}

extension PickerRow where Extra == EmptyView {
    init(
        title: String, detail: String? = nil, note: String? = nil, selected: Bool = false, risk: Bool = false,
        highlighted: Bool = false, opens: Bool = false, action: @escaping () -> Void,
        @ViewBuilder icon: () -> Icon
    ) {
        self.init(
            title: title, detail: detail, note: note, selected: selected, risk: risk, highlighted: highlighted,
            opens: opens, action: action, icon: icon) { EmptyView() }
    }
}

/// A choice in a `PickerList`.
struct PickerOption: Identifiable {
    let id: String
    let symbol: String
    let title: String
    /// Its tooltip.
    let detail: String
    /// Always there, under the title.
    var note: String?
    /// `nil`: as wide as the row.
    var noteWidth: CGFloat? = PickerMetrics.width
    /// A long title goes on in the next line.
    var titleLines = 1
    var selected = false
    var risk = false
    var enabled = true
    let action: () -> Void
}

/// Choices under each other. The arrow keys move through them and Return
/// picks, like in a system menu.
struct PickerList: View {
    let title: String
    let options: [PickerOption]
    /// The option Return takes before any arrow key.
    var startsAt: String?
    @State private var highlighted: String?
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: PickerMetrics.gap) {
            ForEach(options) { option in
                PickerRow(
                    title: option.title, detail: option.detail, note: option.note, selected: option.selected,
                    risk: option.risk, highlighted: option.id == highlighted, action: option.action
                ) {
                    PickerMark(symbol: option.symbol, selected: option.selected, risk: option.risk)
                }
                .overlay {
                    // The chosen row has its own fill; the keys need a sign too.
                    if option.id == highlighted, option.selected {
                        RoundedRectangle(cornerRadius: PickerMetrics.rowRadius)
                            .strokeBorder(AitvarasTokens.Color.Line.focus)
                    }
                }
                .disabled(!option.enabled)
            }
        }
        // As wide as its longest line: nothing in a picker is cut off.
        .frame(minWidth: PickerMetrics.minWidth, alignment: .leading)
        .focusable()
        .focusEffectDisabled()
        .focused($focused)
        .onKeyPress(.downArrow) { move(1) }
        .onKeyPress(.upArrow) { move(-1) }
        .onKeyPress(.return) {
            guard let option = Self.picked(highlighted, in: options) else { return .ignored }
            option.action()
            return .handled
        }
        .onAppear {
            focused = true
            highlighted = startsAt
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }

    private func move(_ step: Int) -> KeyPress.Result {
        highlighted = Self.next(from: highlighted, by: step, in: options)
        return .handled
    }

    /// What Return takes: a row can turn grey after the keys went to it.
    static func picked(_ id: String?, in options: [PickerOption]) -> PickerOption? {
        options.first { $0.id == id && $0.enabled }
    }

    /// The option the keys go to: from the chosen one at first, over
    /// disabled ones, and not past the ends.
    static func next(from id: String?, by step: Int, in options: [PickerOption]) -> String? {
        let open = options.filter(\.enabled)
        guard !open.isEmpty else { return nil }
        guard let at = open.firstIndex(where: { $0.id == id }) ?? open.firstIndex(where: \.selected)
        else { return (step > 0 ? open.first : open.last)?.id }
        return open[min(max(at + step, 0), open.count - 1)].id
    }
}
