import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The words of the activity page.
enum ActivityWords {
    /// "Fix flaky sync test, Website, ran automatically".
    static func line(_ chat: String?, _ project: String?, _ outcome: String) -> String {
        let place = [chat, project].compactMap { $0 }
        if place.isEmpty { return outcome }
        return (place + [outcome.prefix(1).lowercased() + outcome.dropFirst()]).joined(separator: ", ")
    }

    /// "Today", "Yesterday", "Monday, December 14", "December 14, 2024".
    static func day(_ day: Date, now: Date = .now, calendar: Calendar = .current, locale: Locale = .current) -> String {
        if calendar.isDate(day, inSameDayAs: now) { return "Today" }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now), calendar.isDate(day, inSameDayAs: yesterday) {
            return "Yesterday"
        }
        var style = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone).day().month(.wide)
        style = calendar.isDate(day, equalTo: now, toGranularity: .year) ? style.weekday(.wide) : style.year()
        return day.formatted(style)
    }
}

/// The page's column, as wide as a settings page and in the middle.
@MainActor private func column(in bounds: NSRect) -> NSRect {
    let width = max(0, min(AitvarasTokens.Layout.settingsWidth, bounds.width - 2 * AitvarasTokens.Space.lg))
    return NSRect(x: ((bounds.width - width) / 2).rounded(), y: 0, width: width, height: bounds.height)
}

/// A day's title.
final class ActivityDayView: NSTableCellView {
    static let identifier = NSUserInterfaceItemIdentifier("ActivityDay")
    private let title = NSTextField(labelWithString: "")
    var words: String { title.stringValue }

    init() {
        super.init(frame: .zero)
        identifier = Self.identifier
        title.font = .systemFont(ofSize: AitvarasTokens.Text.footnote, weight: .semibold)
        title.textColor = NSColor(AitvarasTokens.Color.Text.secondary)
        title.lineBreakMode = .byTruncatingTail
        addSubview(title)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func show(_ words: String) {
        title.stringValue = words
        needsLayout = true
    }

    override func layout() {
        super.layout()
        let column = column(in: bounds).insetBy(dx: AitvarasTokens.Space.sm, dy: 0)
        let height = title.intrinsicContentSize.height
        title.frame = NSRect(x: column.minX, y: AitvarasTokens.Space.sm, width: column.width, height: height)
    }
}

/// How an action went: a check, a cross for what didn't happen, a red mark
/// for what failed.
private final class OutcomeTile: NSView {
    var outcome: ActivityOutcome = .succeeded { didSet { needsDisplay = true } }

    override func draw(_ dirtyRect: NSRect) {
        let circle = NSBezierPath(ovalIn: bounds)
        let symbol: String
        var tint = NSColor(AitvarasTokens.Color.Text.onAccent)
        switch outcome {
        case .succeeded:
            let stops = AitvarasTokens.Gradient.finished.stops
            NSGradient(colors: stops.map { NSColor($0.color) })?.draw(in: circle, angle: -45)
            symbol = "checkmark"
        case .failed:
            NSColor(AitvarasTokens.Color.State.failed).setFill()
            circle.fill()
            symbol = "exclamationmark"
        case .denied, .cancelled, .interrupted:
            NSColor(AitvarasTokens.Color.Fill.pressed).setFill()
            circle.fill()
            symbol = "xmark"
            tint = NSColor(AitvarasTokens.Color.Text.primary)
        }
        let look = NSImage.SymbolConfiguration(pointSize: AitvarasTokens.Icon.badge, weight: .bold)
            .applying(.init(paletteColors: [tint]))
        guard let image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?
            .withSymbolConfiguration(look) else { return }
        image.draw(in: NSRect(
            x: bounds.midX - image.size.width / 2, y: bounds.midY - image.size.height / 2,
            width: image.size.width, height: image.size.height))
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        needsDisplay = true
    }
}

/// Whether an entry is the first and the last of its day's group.
struct GroupEnds: Equatable { var top = true, bottom = true }

/// An entry's part of its day's group, round only where the group ends.
private final class GroupGround: NSView {
    var ends = GroupEnds() { didSet { if ends != oldValue { needsDisplay = true } } }
    var highlighted = false { didSet { if highlighted != oldValue { needsDisplay = true } } }

    override func draw(_ dirtyRect: NSRect) {
        let radius = AitvarasTokens.Radius.lg
        // Corners that don't belong to it lie outside, where they are cut off.
        var shape = bounds
        if !ends.bottom { (shape.origin.y, shape.size.height) = (shape.minY - radius, shape.height + radius) }
        if !ends.top { shape.size.height += radius }
        NSBezierPath(rect: bounds).setClip()
        NSColor(highlighted ? AitvarasTokens.Color.Surface.selection : AitvarasTokens.Color.Surface.card).setFill()
        NSBezierPath(roundedRect: shape, xRadius: radius, yRadius: radius).fill()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        needsDisplay = true
    }
}

/// One activity entry in its day's group: how it went, the summary, a
/// secondary line with the project and why it ran, and the time. Laid out by
/// hand (no Auto Layout), so a resize costs one frame calculation per
/// visible row.
final class ActivityRowView: NSTableCellView {
    static let identifier = NSUserInterfaceItemIdentifier("ActivityRow")

    var ends = GroupEnds() {
        didSet {
            ground.ends = ends
            needsLayout = true
        }
    }

    private let ground = GroupGround()
    private let line = NSView()
    private let tile = OutcomeTile()
    private let time = NSTextField(labelWithString: "")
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
        line.wantsLayer = true
        addSubview(ground)
        addSubview(line)
        for label in [title, subtitle, time] {
            label.lineBreakMode = .byTruncatingTail
            label.maximumNumberOfLines = 1
            label.cell?.truncatesLastVisibleLine = true
            addSubview(label)
        }
        title.font = .systemFont(ofSize: AitvarasTokens.Text.body)
        subtitle.font = .systemFont(ofSize: AitvarasTokens.Text.caption)
        time.font = .monospacedDigitSystemFont(ofSize: AitvarasTokens.Text.caption, weight: .regular)
        addSubview(tile)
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

    private var warnings: String?
    private var info = ""

    func show(_ row: ActivityRow, highlighted: Bool) {
        let shown = row.detail ?? (explain == nil ? nil : row.summary)
        if details != shown || entry != row.seq { detailsPopover?.close() }
        (details, entry) = (shown, row.seq)
        detailsButton.isHidden = details == nil
        needsLayout = true
        title.stringValue = row.summary
        info = ActivityWords.line(row.chatTitle, row.projectName, row.outcomeText)
        time.stringValue = Date(timeIntervalSince1970: TimeInterval(row.createdMs) / 1000)
            .formatted(.dateTime.hour().minute())
        warnings = CommandWarnings.line(row.warnings)
        toolTip = [row.tool, info, warnings, row.detail].compactMap(\.self).joined(separator: "\n")
        tile.outcome = row.outcome
        isHighlighted = highlighted
        applyColors()
    }

    override func layout() {
        super.layout()
        let column = column(in: bounds)
        ground.frame = column
        let inset = AitvarasTokens.Space.md
        let tileSize = AitvarasTokens.Icon.frameMd
        let textX = column.minX + inset + tileSize + AitvarasTokens.Space.md
        line.isHidden = ends.top
        line.frame = NSRect(x: textX, y: bounds.height - 1, width: max(0, column.maxX - textX), height: 1)
        let buttonSize = AitvarasTokens.Control.heightLg
        let reserved = detailsButton.isHidden ? inset : buttonSize
        detailsButton.frame = NSRect(
            x: column.maxX - buttonSize, y: (bounds.height - buttonSize) / 2,
            width: buttonSize, height: buttonSize)
        // As the cell draws it, or it ends in "…".
        let timeSize = time.cell?.cellSize ?? time.intrinsicContentSize
        time.frame = NSRect(
            x: column.maxX - reserved - timeSize.width, y: (bounds.height - timeSize.height) / 2,
            width: timeSize.width, height: timeSize.height)
        let width = max(0, time.frame.minX - AitvarasTokens.Space.md - textX)

        let titleHeight: CGFloat = 17
        let subtitleHeight: CGFloat = 14
        let top = (bounds.height - titleHeight - subtitleHeight - 2) / 2
        // Flipped: false (table cells use bottom-left origin).
        title.frame = NSRect(x: textX, y: bounds.height - top - titleHeight, width: width, height: titleHeight)
        subtitle.frame = NSRect(x: textX, y: top, width: width, height: subtitleHeight)
        tile.frame = NSRect(
            x: column.minX + inset, y: (bounds.height - tileSize) / 2, width: tileSize, height: tileSize)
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
                    // Whole here: the line may have had no room for it.
                    Text(info)
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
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
            time.textColor = NSColor(AitvarasTokens.Color.Text.secondary)
            line.layer?.backgroundColor = NSColor(AitvarasTokens.Color.Line.separator).cgColor
            ground.highlighted = isHighlighted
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
}
