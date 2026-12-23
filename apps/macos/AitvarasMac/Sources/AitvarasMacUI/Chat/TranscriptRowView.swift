import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// One transcript row, laid out by hand from its `RowLayout` with the same
/// heights the table measured. Text is selectable.
final class TranscriptRowView: NSTableCellView {
    static let identifier = NSUserInterfaceItemIdentifier("TranscriptRow")

    private let block = NSView()
    private var rowLayout = RowLayout(parts: [])
    private var panelView: NSHostingView<TurnPanel>?
    /// One view per part, in order.
    private(set) var partViews: [NSView] = []
    /// Keys of parts whose views can be kept when the row shows again
    /// (a streaming answer's finished blocks).
    private var partKeys: [String?] = []
    /// Part heights the caller measured already, if any.
    private var partHeights: [CGFloat]?

    override var isFlipped: Bool { true }

    init() {
        super.init(frame: .zero)
        identifier = Self.identifier
        block.wantsLayer = true
        block.layer?.cornerRadius = AitvarasTokens.Radius.lg
        addSubview(block)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    /// Shows `layout`. With `keys`, a part whose key matches one shown
    /// before keeps its view; with `heights`, parts aren't measured again.
    func show(
        _ layout: RowLayout, keys: [String?]? = nil, heights: [CGFloat]? = nil
    ) {
        rowLayout = layout
        partHeights = heights
        var kept: [String: NSView] = [:]
        let wanted = Set((keys ?? []).compactMap { $0 })
        for (key, view) in zip(partKeys, partViews) {
            if let key, wanted.contains(key) {
                kept[key] = view
            } else {
                view.removeFromSuperview()
            }
        }
        partKeys = keys ?? Array(repeating: nil, count: layout.parts.count)
        partViews = zip(layout.parts, partKeys).map { part, key in
            if let key, let view = kept[key] { return view }
            let view: NSView = switch part {
            case .text(let text): Self.label(text)
            case .buttons(let buttons): ButtonBar(buttons)
            case .card(let content, let inputs): NSHostingView(rootView: AskCard(content: content, inputs: inputs))
            case .line(let line): QuietLineView(line)
            case .markdown(let part): MarkdownPartView(part)
            case .attachments(let tiles, let open):
                NSHostingView(rootView: AttachmentTiles(tiles: tiles, open: { open($0.id) }))
            }
            addSubview(view)
            return view
        }
        if let panel = layout.panel {
            if let panelView {
                if panelView.rootView.model !== panel { panelView.rootView = TurnPanel(model: panel) }
            } else {
                let view = NSHostingView(rootView: TurnPanel(model: panel))
                view.sizingOptions = []
                addSubview(view)
                panelView = view
            }
        } else {
            panelView?.removeFromSuperview()
            panelView = nil
        }
        applyColors()
        needsLayout = true
    }

    override func layout() {
        super.layout()
        if let panelView, let panel = rowLayout.panel {
            let column = RowLayout.column(in: bounds.width)
            // Full height also while it closes: the shape inside shrinks.
            panelView.frame = NSRect(
                x: column.x, y: bounds.height - rowLayout.rowPadding - panel.height,
                width: column.width, height: panel.panelHeight)
        }
        let width = rowLayout.contentWidth(in: bounds.width)
        let frame = rowLayout.blockFrame(in: bounds.size)
        block.isHidden = rowLayout.background == nil
        block.frame = frame
        // One line fills its box only with a corner that fits.
        block.layer?.cornerRadius = min(AitvarasTokens.Radius.lg, frame.height / 2)
        let x = frame.minX + rowLayout.padding.width
        var y = frame.minY + rowLayout.padding.height
        // The line height's extra space is all above the line.
        if case .bubble = rowLayout.style { y -= RowStyle.extraLeading / 2 }
        for (index, (part, view)) in zip(rowLayout.parts, partViews).enumerated() {
            let height = partHeights.map { $0[index] } ?? rowLayout.height(of: part, width: width - rowLayout.inset(of: index))
            let inset = rowLayout.inset(of: index)
            view.frame = NSRect(x: x + inset, y: y, width: width - inset, height: height)
            y += height + RowLayout.partGap
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    private func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            if let background = rowLayout.background {
                block.layer?.backgroundColor = NSColor(background).cgColor
            }
        }
    }

    static func label(_ text: NSAttributedString) -> NSTextField {
        let field = FileLinkField(wrappingLabelWithString: "")
        field.isEditable = false
        field.isSelectable = true
        // Links open on click: web and mail links in the browser or mail
        // app, files in Quick Look.
        field.allowsEditingTextAttributes = true
        field.drawsBackground = false
        field.attributedStringValue = text
        return field
    }
}

/// Buttons in one row, leading-aligned.
final class ButtonBar: NSView {
    private let buttons: [(NSButton, RowButton)]

    init(_ specs: [RowButton]) {
        buttons = specs.map { spec in
            let button = NSButton(title: spec.title, target: nil, action: nil)
            button.bezelStyle = .push
            button.controlSize = .regular
            if spec.kind == .primary { button.bezelColor = .controlAccentColor }
            if spec.kind == .destructive { button.hasDestructiveAction = true }
            return (button, spec)
        }
        super.init(frame: .zero)
        for (index, (button, _)) in buttons.enumerated() {
            button.tag = index
            button.target = self
            button.action = #selector(pressed(_:))
            addSubview(button)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }

    @objc private func pressed(_ sender: NSButton) {
        // One answer per card: the row changes once the core has it.
        buttons.forEach { $0.0.isEnabled = false }
        buttons[sender.tag].1.action()
    }

    /// The width the buttons take.
    static func width(of specs: [RowButton]) -> CGFloat {
        let widths = ButtonBar(specs).buttons.map { $0.0.fittingSize.width }
        return ceil(widths.reduce(0, +) + CGFloat(max(0, specs.count - 1)) * AitvarasTokens.Space.sm)
    }

    override func layout() {
        super.layout()
        var x: CGFloat = 0
        for (button, _) in buttons {
            let width = button.fittingSize.width
            button.frame = NSRect(x: x, y: 0, width: width, height: bounds.height)
            x += width + AitvarasTokens.Space.sm
        }
    }
}
