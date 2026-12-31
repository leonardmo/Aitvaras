import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// One activity entry: a state dot, the summary, and a secondary line with
/// how it ended, the project and the time. Laid out by hand (no Auto
/// Layout), so a resize costs one frame calculation per visible row.
final class ActivityRowView: NSTableCellView {
    static let identifier = NSUserInterfaceItemIdentifier("ActivityRow")

    private let dot = NSView()
    private let title = NSTextField(labelWithString: "")
    private let subtitle = NSTextField(labelWithString: "")
    private let detailsButton = NSButton()
    private var details: String?
    /// Set before `show`.
    var explain: AskExplanation?
    private var entry: UInt64?
    private var detailsPopover: NSPopover?
    private var isHighlighted = false

    init() {
        super.init(frame: .zero)
        identifier = Self.identifier
        wantsLayer = true
        dot.wantsLayer = true
        dot.layer?.cornerRadius = AitvarasTokens.Icon.badge / 2
        for label in [title, subtitle] {
            label.lineBreakMode = .byTruncatingTail
            label.maximumNumberOfLines = 1
            label.cell?.truncatesLastVisibleLine = true
            addSubview(label)
        }
        title.font = .systemFont(ofSize: AitvarasTokens.Text.body)
        subtitle.font = .systemFont(ofSize: AitvarasTokens.Text.caption)
        addSubview(dot)
        detailsButton.image = NSImage(systemSymbolName: "chevron.down", accessibilityDescription: "Show details")
        detailsButton.setAccessibilityLabel("Show activity details")
        detailsButton.isBordered = false
        detailsButton.target = self
        detailsButton.action = #selector(showDetails)
        addSubview(detailsButton)
        applyColors()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    private var outcome: ActivityOutcome = .succeeded
    private var warnings: String?
    private var info = ""

    func show(_ row: ActivityRow, highlighted: Bool) {
        let shown = row.detail ?? (explain == nil ? nil : row.summary)
        if details != shown || entry != row.seq { detailsPopover?.close() }
        (details, entry) = (shown, row.seq)
        detailsButton.isHidden = details == nil
        needsLayout = true
        title.stringValue = row.summary
        var parts = [row.outcomeText]
        if let project = row.projectName { parts.append(project) }
        parts.append(Self.time(row.createdMs))
        info = parts.joined(separator: ", ")
        warnings = CommandWarnings.line(row.warnings)
        toolTip = [row.tool, warnings, row.detail].compactMap(\.self).joined(separator: "\n")
        outcome = row.outcome
        isHighlighted = highlighted
        applyColors()
    }

    override func layout() {
        super.layout()
        let inset = AitvarasTokens.Space.lg
        let dotSize = AitvarasTokens.Icon.badge
        let textX = inset + dotSize + AitvarasTokens.Space.md
        let buttonSize = AitvarasTokens.Control.heightLg
        let reserved = detailsButton.isHidden ? 0 : buttonSize
        let width = max(0, bounds.width - textX - inset - reserved)
        detailsButton.frame = NSRect(
            x: bounds.width - inset - reserved, y: (bounds.height - buttonSize) / 2,
            width: buttonSize, height: buttonSize)

        let titleHeight: CGFloat = 17
        let subtitleHeight: CGFloat = 14
        let top = (bounds.height - titleHeight - subtitleHeight - 2) / 2
        // Flipped: false (table cells use bottom-left origin).
        title.frame = NSRect(x: textX, y: bounds.height - top - titleHeight, width: width, height: titleHeight)
        subtitle.frame = NSRect(x: textX, y: top, width: width, height: subtitleHeight)
        dot.frame = NSRect(
            x: inset, y: title.frame.midY - dotSize / 2, width: dotSize, height: dotSize)
    }

    @objc private func showDetails() {
        guard let details else { return }
        if let detailsPopover, detailsPopover.isShown {
            detailsPopover.close()
            return
        }
        let popover = NSPopover()
        popover.behavior = .transient
        popover.contentViewController = NSHostingController(rootView:
            ScrollView {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                    Text(details)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let explain { ExplainBlock(explaining: Explaining(), ask: explain) }
                }
                .padding(AitvarasTokens.Space.md)
            }
            .frame(width: 350)
            .frame(maxHeight: 240)
        )
        detailsPopover = popover
        popover.show(relativeTo: detailsButton.bounds, of: detailsButton, preferredEdge: .maxY)
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    private func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            title.textColor = NSColor(AitvarasTokens.Color.Text.primary)
            showSubtitle()
            dot.layer?.backgroundColor = NSColor(Self.color(outcome)).cgColor
            layer?.backgroundColor = isHighlighted
                ? NSColor(AitvarasTokens.Color.Surface.selection).cgColor
                : nil
        }
    }

    /// The warnings come first, so a narrow row never cuts them off.
    private func showSubtitle() {
        let style = NSMutableParagraphStyle()
        style.lineBreakMode = .byTruncatingTail
        func part(_ text: String, _ color: SwiftUI.Color) -> NSAttributedString {
            NSAttributedString(string: text, attributes: [
                .font: NSFont.systemFont(ofSize: AitvarasTokens.Text.caption),
                .foregroundColor: NSColor(color), .paragraphStyle: style,
            ])
        }
        let text = NSMutableAttributedString()
        if let warnings {
            text.append(CommandWarnings.marked(warnings, size: AitvarasTokens.Text.caption))
            text.append(part("   ", AitvarasTokens.Color.Text.secondary))
        }
        text.append(part(info, AitvarasTokens.Color.Text.secondary))
        subtitle.attributedStringValue = text
    }

    private static func color(_ outcome: ActivityOutcome) -> SwiftUI.Color {
        switch outcome {
        case .succeeded: AitvarasTokens.Color.State.finished
        case .failed: AitvarasTokens.Color.State.failed
        case .denied: AitvarasTokens.Color.State.failed
        case .cancelled, .interrupted: AitvarasTokens.Color.State.stopped
        }
    }

    private static let timeFormat: Date.FormatStyle = .dateTime.hour().minute()
    private static let dayFormat: Date.FormatStyle = .dateTime.day().month(.abbreviated).hour().minute()

    static func time(_ ms: UInt64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(ms) / 1000)
        return Calendar.current.isDateInToday(date)
            ? date.formatted(timeFormat) : date.formatted(dayFormat)
    }
}
