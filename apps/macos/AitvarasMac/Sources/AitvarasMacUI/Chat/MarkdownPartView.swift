import AitvarasCore
import AitvarasTokens
import AppKit
import ImageIO
import SwiftUI

/// Draws one `MarkdownPart` at the height it measured.
final class MarkdownPartView: NSView {
    let part: MarkdownPart
    let content: NSView
    let markerLabel: NSTextField?
    private var bars: [NSView] = []

    override var isFlipped: Bool { true }

    init(_ part: MarkdownPart) {
        self.part = part
        content = switch part.content {
        case .text(let text): TranscriptRowView.label(text)
        case .code(let code, let language, let cut, let run):
            CodeBlockView(code: code, language: language, cut: cut, run: run)
        case .math(let tex, let rendered): MathBlockView(tex: tex, rendered: rendered)
        case .table(let table): TableBlockView(table)
        case .image(let alt, let file): ImageBlockView(alt: alt, file: file)
        case .rule: RuleView()
        }
        markerLabel = part.marker.map(TranscriptRowView.label)
        super.init(frame: .zero)
        content.alphaValue = part.opacity
        for _ in 0..<part.quote {
            let bar = NSView()
            bar.wantsLayer = true
            bars.append(bar)
            addSubview(bar)
        }
        addSubview(content)
        if let markerLabel { addSubview(markerLabel) }
        applyColors()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func layout() {
        super.layout()
        let width = part.contentWidth(bounds.width)
        let top = part.spaceBefore
        let height = part.contentHeight(width: width)
        for (index, bar) in bars.enumerated() {
            bar.frame = NSRect(
                x: CGFloat(index) * MarkdownPart.quoteIndent, y: top, width: 2, height: height)
        }
        content.frame = NSRect(x: part.inset, y: top, width: width, height: height)
        if let markerLabel {
            let markerWidth = MarkdownPart.listIndent - AitvarasTokens.Space.xs
            let lineHeight = TextMeasure.height(of: markerLabel.attributedStringValue, width: markerWidth)
            markerLabel.frame = NSRect(
                x: part.inset - MarkdownPart.listIndent, y: top, width: markerWidth, height: lineHeight)
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    private func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            for bar in bars {
                bar.layer?.backgroundColor = NSColor(AitvarasTokens.Color.Line.border).cgColor
            }
        }
    }
}

/// What the Run button of a code block does.
struct RunOffer {
    let commands: Commands
    let command: SuggestedCommand
}

/// A code block: language, a Run button for a command the agent suggests,
/// and a Copy button above the code.
final class CodeBlockView: NSView {
    private let header: NSTextField
    let copyButton: NSButton
    let runButton: NSButton?
    private let run: RunOffer?
    private let body: NSTextField
    private let note: NSTextField?
    let code: String
    /// Where Copy puts the code; tests use their own.
    var pasteboard = NSPasteboard.general

    override var isFlipped: Bool { true }

    init(code: String, language: String?, cut: Bool, run: RunOffer? = nil) {
        self.code = code
        self.run = run
        runButton = run.map { _ in NSButton(title: "", target: nil, action: nil) }
        header = TranscriptRowView.label(RowStyle.caption(language ?? "", color: AitvarasTokens.Color.Text.tertiary))
        copyButton = NSButton(title: "Copy", target: nil, action: nil)
        copyButton.bezelStyle = .accessoryBarAction
        copyButton.controlSize = .small
        body = TranscriptRowView.label(MarkdownPart.codeText(code))
        note = cut ? TranscriptRowView.label(MarkdownPart.cutNote) : nil
        // Not part of the code: a selection leaves them out.
        header.isSelectable = false
        note?.isSelectable = false
        super.init(frame: .zero)
        wantsLayer = true
        layer?.cornerRadius = AitvarasTokens.Radius.lg
        layer?.borderWidth = 1
        copyButton.target = self
        copyButton.action = #selector(copy(_:))
        [header, copyButton, body].forEach(addSubview)
        if let note { addSubview(note) }
        if let runButton {
            runButton.bezelStyle = .accessoryBarAction
            runButton.controlSize = .small
            runButton.image = NSImage(systemSymbolName: "play.fill", accessibilityDescription: nil)
            runButton.imagePosition = .imageLeading
            runButton.imageScaling = .scaleProportionallyDown
            // Never by a key: Space or Return on it is no click on Run.
            runButton.refusesFirstResponder = true
            runButton.target = self
            runButton.action = #selector(run(_:))
            addSubview(runButton)
            followRun()
        }
        applyColors()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    @objc func copy(_ sender: Any?) {
        pasteboard.clearContents()
        pasteboard.setString(code, forType: .string)
        copyButton.title = "Copied"
    }

    @objc private func run(_ sender: Any?) {
        guard let run else { return }
        run.commands.press(run.command)
    }

    /// Keeps the button's words in step with the command.
    private func followRun() {
        guard let run, let runButton else { return }
        let title = withObservationTracking {
            run.commands.title(for: run.command)
        } onChange: { [weak self] in
            DispatchQueue.main.async { self?.followRun() }
        }
        guard runButton.title != title else { return }
        runButton.title = title
        needsLayout = true
    }

    override func layout() {
        super.layout()
        let pad = MarkdownPart.codePadding
        let inner = bounds.width - 2 * pad
        let buttonWidth = copyButton.fittingSize.width
        copyButton.frame = NSRect(
            x: bounds.width - pad - buttonWidth, y: pad, width: buttonWidth, height: MarkdownPart.codeHeader)
        var buttons = copyButton.frame.minX
        if let runButton {
            let width = runButton.fittingSize.width
            runButton.frame = NSRect(
                x: buttons - AitvarasTokens.Space.xs - width, y: pad, width: width, height: MarkdownPart.codeHeader)
            buttons = runButton.frame.minX
        }
        header.frame = NSRect(
            x: pad, y: pad, width: max(0, buttons - pad - AitvarasTokens.Space.xs), height: MarkdownPart.codeHeader)
        let bodyHeight = TextMeasure.height(of: body.attributedStringValue, width: inner)
        body.frame = NSRect(x: pad, y: pad + MarkdownPart.codeHeader, width: inner, height: bodyHeight)
        if let note {
            note.frame = NSRect(
                x: pad, y: body.frame.maxY, width: inner,
                height: TextMeasure.height(of: note.attributedStringValue, width: inner))
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    private func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = NSColor(AitvarasTokens.Color.Surface.code).cgColor
            layer?.borderColor = NSColor(AitvarasTokens.Color.Line.separator).cgColor
        }
    }
}

/// Display math, centered; its source in mono when it couldn't be drawn.
final class MathBlockView: NSView {
    private let imageView: NSImageView?
    private let source: NSTextField?
    /// Behind a drawn formula: its place in a selection.
    private let selected: FormulaField?
    private let rendered: MathImage?

    override var isFlipped: Bool { true }

    init(tex: String, rendered: MathImage?) {
        self.rendered = rendered
        if let rendered {
            let view = NSImageView(image: rendered.image)
            view.imageScaling = .scaleProportionallyDown
            imageView = view
            source = nil
            selected = FormulaField(tex)
        } else {
            imageView = nil
            source = TranscriptRowView.label(MarkdownPart.mathSource(tex))
            selected = nil
        }
        super.init(frame: .zero)
        if let imageView {
            if let selected { addSubview(selected) }
            imageView.toolTip = tex
            addSubview(imageView)
        }
        if let source { addSubview(source) }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    /// Whether it fell back to the LaTeX source.
    var showsSource: Bool { source != nil }

    override func layout() {
        super.layout()
        if let rendered, let imageView {
            let size = rendered.fitted(width: bounds.width)
            imageView.frame = NSRect(
                x: (bounds.width - size.width) / 2, y: AitvarasTokens.Space.xs,
                width: size.width, height: size.height)
            selected?.frame = imageView.frame
        }
        source?.frame = bounds
    }
}

/// What a selection marks and copies of a drawn formula: no text of its
/// own, a fill while selected.
final class FormulaField: NSTextField {
    convenience init(_ tex: String) {
        self.init(labelWithAttributedString: MarkdownPart.formula(tex))
        isSelectable = true
        setAccessibilityElement(false)
    }

    override func draw(_ dirtyRect: NSRect) {
        let text = attributedStringValue
        guard text.length > 0,
              let color = text.attribute(.backgroundColor, at: 0, effectiveRange: nil) as? NSColor else { return }
        color.setFill()
        bounds.fill()
    }
}

/// A table on a grid, header bold on a fill.
final class TableBlockView: NSView {
    private let table: TableModel
    private var labels: [[NSTextField]] = []

    override var isFlipped: Bool { true }

    init(_ table: TableModel) {
        self.table = table
        super.init(frame: .zero)
        labels = table.cells.map { row in
            row.map { text in
                let label = TranscriptRowView.label(text)
                addSubview(label)
                return label
            }
        }
        applyColors()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func layout() {
        super.layout()
        let layout = table.layout(width: bounds.width)
        var y: CGFloat = 1
        for (rowIndex, row) in labels.enumerated() {
            var x: CGFloat = 1
            for (column, label) in row.enumerated() where column < layout.columns.count {
                let width = layout.columns[column]
                label.frame = NSRect(
                    x: x + TableModel.cellPadding, y: y + TableModel.cellPadding,
                    width: max(1, width - 2 * TableModel.cellPadding),
                    height: layout.rows[rowIndex] - 2 * TableModel.cellPadding)
                x += width + 1
            }
            y += layout.rows[rowIndex] + 1
        }
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let layout = table.layout(width: bounds.width)
        let tableWidth = min(bounds.width, layout.width)
        NSColor(AitvarasTokens.Color.Line.separator).setFill()
        var y: CGFloat = 0
        for height in layout.rows {
            y += height + 1
            NSRect(x: 0, y: y, width: tableWidth, height: 1).fill()
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    private func applyColors() {
        needsDisplay = true
    }
}

/// A picture of the chat, loaded off the main thread and first brought here if
/// it is on another device. Its size came from the core, so the row's height
/// never changes when it arrives.
final class ImageBlockView: NSView {
    /// What stands in the picture's place until it is there.
    enum Waiting: Equatable { case loading, asks, failed(String) }

    let imageView = NSImageView()
    private(set) var waiting: Waiting?
    private let note = NSTextField(labelWithString: "")
    private let symbol = NSImageView()
    private let file: MarkdownPart.ImageFile
    private var path: String?

    override var isFlipped: Bool { true }

    init(alt: String, file: MarkdownPart.ImageFile) {
        self.file = file
        super.init(frame: .zero)
        imageView.imageScaling = .scaleProportionallyUpOrDown
        imageView.toolTip = alt.isEmpty ? nil : alt
        imageView.setAccessibilityLabel(alt.isEmpty ? "Image" : alt)
        addSubview(imageView)
        if let path = file.path {
            show(path)
            return
        }
        wantsLayer = true
        note.lineBreakMode = .byTruncatingTail
        note.maximumNumberOfLines = 3
        note.cell?.wraps = true
        symbol.contentTintColor = NSColor(AitvarasTokens.Color.Text.tertiary)
        // The field itself speaks.
        note.setAccessibilityElement(false)
        symbol.setAccessibilityElement(false)
        addSubview(note)
        addSubview(symbol)
        if let offer = file.offer {
            if let path = offer.shelf.path(offer) {
                show(path)
            } else if offer.shelf.isComing(offer) {
                load(asked: false)
            } else if let why = offer.shelf.failure(offer) {
                wait(.failed(why))
            } else if offer.loadsItself {
                load(asked: false)
            } else {
                wait(.asks)
            }
        }
    }

    private func show(_ path: String) {
        self.path = path
        wait(nil)
        Task.detached(priority: .userInitiated) {
            let image = Self.thumbnail(path: path)
            await MainActor.run { [weak self] in self?.arrived(image) }
        }
    }

    private func arrived(_ image: NSImage?) {
        imageView.image = image
        // The cache may have made room for others since.
        if image == nil, let offer = file.offer {
            path = nil
            wait(.failed(offer.shelf.unreadable(offer)))
        }
        needsDisplay = true
    }

    /// Brings the picture here. It goes on when this view is gone.
    func load(asked: Bool) {
        guard let offer = file.offer, waiting != .loading else { return }
        wait(.loading)
        Task { [weak self] in
            do {
                let path = try await offer.shelf.bring(offer, asked: asked)
                self?.show(path)
            } catch {
                self?.wait(.failed(AppSession.describe(error)))
            }
        }
    }

    private func wait(_ now: Waiting?) {
        waiting = now
        let quiet = AitvarasTokens.Color.Text.tertiary
        let text = NSMutableAttributedString()
        switch waiting {
        case .loading: text.append(RowStyle.caption("Loading picture…", color: quiet, centered: true))
        case .asks:
            text.append(RowStyle.caption("Show Picture", color: AitvarasTokens.Color.Text.link, centered: true))
            let size = file.offer.map { Int64(clamping: $0.picture.bytes).formatted(.byteCount(style: .file)) }
            text.append(RowStyle.caption(" (\(size ?? ""))", color: quiet, centered: true))
        case .failed(let why):
            text.append(RowStyle.caption(why + " ", color: quiet, centered: true))
            text.append(RowStyle.caption("Try Again", color: AitvarasTokens.Color.Text.link, centered: true))
        case nil: break
        }
        note.attributedStringValue = text
        let failed = if case .failed = waiting { true } else { false }
        symbol.image = NSImage(
            systemSymbolName: failed ? "arrow.clockwise.circle" : "photo", accessibilityDescription: nil)
        toolTip = waiting == nil ? nil : text.string
        setAccessibilityElement(waiting != nil)
        setAccessibilityRole(waiting == .loading ? .staticText : .button)
        setAccessibilityLabel(text.string)
        needsLayout = true
        needsDisplay = true
        window?.invalidateCursorRects(for: self)
    }

    override func accessibilityPerformPress() -> Bool {
        guard waiting != nil, waiting != .loading else { return false }
        load(asked: true)
        return true
    }

    /// The field in the picture's place.
    override func draw(_ dirtyRect: NSRect) {
        guard file.path == nil, imageView.image == nil else { return }
        NSColor(AitvarasTokens.Color.Fill.secondary).setFill()
        NSBezierPath(
            roundedRect: imageView.frame, xRadius: AitvarasTokens.Radius.sm, yRadius: AitvarasTokens.Radius.sm
        ).fill()
    }

    /// Longest side decoded: twice the widest the column draws it, so a
    /// large picture never decodes at full size.
    static let maxDecodedSide = 2_048

    /// The picture decoded at most `maxDecodedSide` pixels on its longest
    /// side; nil when it can't be read.
    nonisolated static func thumbnail(path: String) -> NSImage? {
        guard let image = decode(path: path) else { return nil }
        return NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height))
    }

    nonisolated static func decode(path: String) -> CGImage? {
        guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxDecodedSide,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func layout() {
        super.layout()
        let size = MarkdownPart.imageSize(file.pixels, width: bounds.width)
        imageView.frame = NSRect(origin: .zero, size: size)
        let room = imageView.frame.insetBy(dx: AitvarasTokens.Space.s, dy: AitvarasTokens.Space.xs)
        let words = waiting == nil || room.width <= 0
            ? .zero : note.sizeThatFits(NSSize(width: room.width, height: .greatestFiniteMagnitude))
        let fits = room.width >= 120 && words.height <= room.height
        note.isHidden = waiting == nil || !fits
        symbol.isHidden = waiting == nil || waiting == .loading || fits
        note.frame = NSRect(
            x: room.minX, y: room.midY - words.height / 2, width: max(0, room.width), height: words.height)
        let side = min(AitvarasTokens.Text.body, size.width, size.height)
        symbol.frame = NSRect(
            x: (size.width - side) / 2, y: (size.height - side) / 2, width: side, height: side)
    }

    override func resetCursorRects() {
        guard path != nil || waiting == .asks || isFailed else { return }
        addCursorRect(imageView.frame, cursor: .pointingHand)
    }

    private var isFailed: Bool { if case .failed = waiting { true } else { false } }

    /// A badge opens its link; a picture opens in Quick Look.
    override func mouseUp(with event: NSEvent) {
        guard imageView.frame.contains(convert(event.locationInWindow, from: nil))
        else { return super.mouseUp(with: event) }
        if let waiting {
            if waiting != .loading { load(asked: true) }
        } else if let link = file.link {
            open(link)
        } else if let path, let offer = file.offer {
            offer.show(path)
        } else if let path {
            preview(path)
        }
    }

    /// Opens the picture's link; tests replace it.
    var open: (URL) -> Void = { NSWorkspace.shared.open($0) }
    /// Opens the picture in Quick Look; tests replace it.
    var preview: (String) -> Void = { FilePreview.open($0) }
}

final class RuleView: NSView {
    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        NSColor(AitvarasTokens.Color.Line.separator).setFill()
        NSRect(x: 0, y: floor(bounds.height / 2), width: bounds.width, height: 1).fill()
    }
}
