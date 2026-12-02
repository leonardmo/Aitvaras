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
        applyColors()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    private var outcome: ActivityOutcome = .succeeded

    func show(_ row: ActivityRow, highlighted: Bool) {
        title.stringValue = row.summary
        var parts = [row.outcomeText]
        if let project = row.projectName { parts.append(project) }
        parts.append(Self.time(row.createdMs))
        subtitle.stringValue = parts.joined(separator: " · ")
        toolTip = row.detail.map { "\(row.tool)\n\($0)" } ?? row.tool
        outcome = row.outcome
        isHighlighted = highlighted
        applyColors()
    }

    override func layout() {
        super.layout()
        let inset = AitvarasTokens.Space.lg
        let dotSize = AitvarasTokens.Icon.badge
        let textX = inset + dotSize + AitvarasTokens.Space.md
        let width = max(0, bounds.width - textX - inset)
        let titleHeight: CGFloat = 17
        let subtitleHeight: CGFloat = 14
        let top = (bounds.height - titleHeight - subtitleHeight - 2) / 2
        // Flipped: false (table cells use bottom-left origin).
        title.frame = NSRect(x: textX, y: bounds.height - top - titleHeight, width: width, height: titleHeight)
        subtitle.frame = NSRect(x: textX, y: top, width: width, height: subtitleHeight)
        dot.frame = NSRect(
            x: inset, y: title.frame.midY - dotSize / 2, width: dotSize, height: dotSize)
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    private func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            title.textColor = NSColor(AitvarasTokens.Color.Text.primary)
            subtitle.textColor = NSColor(AitvarasTokens.Color.Text.secondary)
            dot.layer?.backgroundColor = NSColor(Self.color(outcome)).cgColor
            layer?.backgroundColor = isHighlighted
                ? NSColor(AitvarasTokens.Color.Surface.selection).cgColor
                : nil
        }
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
