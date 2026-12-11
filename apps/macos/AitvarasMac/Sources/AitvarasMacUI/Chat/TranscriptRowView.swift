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
    /// One view per part, in order.
    private var partViews: [NSView] = []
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
        _ layout: RowLayout, inputs: QuestionInputs,
        keys: [String?]? = nil, heights: [CGFloat]? = nil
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
        inputs.read = []
        partViews = zip(layout.parts, partKeys).map { part, key in
            if let key, let view = kept[key] { return view }
            let view: NSView = switch part {
            case .text(let text): Self.label(text)
            case .buttons(let buttons): ButtonBar(buttons)
            case .question(let question): QuestionControl(question, inputs: inputs)
            case .markdown(let part): MarkdownPartView(part)
            }
            addSubview(view)
            return view
        }
        applyColors()
        needsLayout = true
    }

    override func layout() {
        super.layout()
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
            let height = partHeights.map { $0[index] } ?? rowLayout.height(of: part, width: width)
            view.frame = NSRect(x: x, y: y, width: width, height: height)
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
        let field = NSTextField(wrappingLabelWithString: "")
        field.isEditable = false
        field.isSelectable = true
        // Links open on click (only web and mail links reach here).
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

/// A question: prompt, options in a pop-up, and a field for a typed answer.
private final class QuestionControl: NSView {
    private let prompt: NSTextField
    private let popup = NSPopUpButton()
    private let field = NSTextField()
    private let question: QuestionView

    init(_ question: QuestionView, inputs: QuestionInputs) {
        self.question = question
        prompt = NSTextField(wrappingLabelWithString: "")
        prompt.attributedStringValue = RowStyle.body(question.prompt)
        super.init(frame: .zero)
        popup.addItems(withTitles: question.options.map(\.label))
        if question.options.isEmpty { popup.isHidden = true }
        field.placeholderString = "Or type an answer"
        field.isHidden = !question.freeText
        [prompt, popup, field].forEach(addSubview)
        inputs.read.append { [weak self] in
            guard let self else { return QuestionAnswer(question: question.id, values: []) }
            let typed = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            let value = typed.isEmpty ? popup.titleOfSelectedItem ?? "" : typed
            return QuestionAnswer(question: question.id, values: value.isEmpty ? [] : [value])
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }

    override func layout() {
        super.layout()
        let promptHeight = TextMeasure.height(of: prompt.attributedStringValue, width: bounds.width)
        prompt.frame = NSRect(x: 0, y: 0, width: bounds.width, height: promptHeight)
        var y = promptHeight + RowLayout.partGap
        popup.frame = NSRect(x: 0, y: y, width: min(bounds.width, 320), height: RowLayout.fieldHeight)
        y += RowLayout.fieldHeight + RowLayout.partGap
        field.frame = NSRect(x: 0, y: y, width: min(bounds.width, 320), height: RowLayout.fieldHeight)
    }
}
