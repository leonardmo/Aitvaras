import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftMath
import SwiftUI

/// One Markdown block as a transcript part (chat.md, "Readable answers").
/// Measured and drawn from the same values, like every `RowLayout` part:
/// `height(width:)` is what `MarkdownPartView` lays out.
@MainActor
struct MarkdownPart {
    enum Content {
        case text(NSAttributedString)
        /// `run`: the user can run it from here.
        case code(code: String, language: String?, cut: Bool, run: RunOffer? = nil)
        /// Display math; its LaTeX source in mono when it can't be drawn.
        case math(tex: String, rendered: MathImage?)
        case table(TableModel)
        case image(alt: String, file: ImageFile)
        case rule
    }

    struct ImageFile {
        /// Where it is on this Mac; nil for one that is on another device.
        var path: String?
        let pixels: CGSize
        /// What brings it from another device; nil while nothing can.
        var offer: PictureOffer? = nil
        /// Opened on click: the link around the picture (a badge).
        var link: URL? = nil
    }

    var content: Content
    /// Leading inset for lists and quotes.
    var inset: CGFloat = 0
    var quote: Int = 0
    var marker: NSAttributedString?
    /// Extra space above, before headings and between paragraphs.
    var spaceBefore: CGFloat = 0
    /// Below 1 while a streaming block fades in.
    var opacity: CGFloat = 1

    static let listIndent = AitvarasTokens.Space.xl + AitvarasTokens.Space.xs
    static let quoteIndent = AitvarasTokens.Space.md
    static let codePadding = AitvarasTokens.Space.md
    static let codeHeader = AitvarasTokens.Control.heightSm
    static let maxImageHeight: CGFloat = 480
    static let ruleHeight = 2 * AitvarasTokens.Space.s + 1

    func contentWidth(_ width: CGFloat) -> CGFloat { max(20, width - inset) }

    func height(width: CGFloat) -> CGFloat {
        spaceBefore + contentHeight(width: contentWidth(width))
    }

    func contentHeight(width: CGFloat) -> CGFloat {
        switch content {
        case .text(let text):
            return TextMeasure.height(of: text, width: width)
        case .code(let code, _, let cut, _):
            let inner = width - 2 * Self.codePadding
            return Self.codeHeader + TextMeasure.height(of: Self.codeText(code), width: inner)
                + (cut ? TextMeasure.height(of: Self.cutNote, width: inner) : 0)
                + 2 * Self.codePadding
        case .math(let tex, let rendered):
            guard let rendered else { return TextMeasure.height(of: Self.mathSource(tex), width: width) }
            return ceil(rendered.fitted(width: width).height) + 2 * AitvarasTokens.Space.xs
        case .table(let table):
            return table.layout(width: width).height
        case .image(_, let file):
            return ceil(Self.imageSize(file.pixels, width: width).height)
        case .rule:
            return Self.ruleHeight
        }
    }

    /// A picture at its pixel size in points (charts are usually rendered
    /// at screen resolution), scaled down to the column and a height cap.
    static func imageSize(_ pixels: CGSize, width: CGFloat) -> CGSize {
        guard pixels.width > 0, pixels.height > 0 else { return .zero }
        let scale = min(1, width / pixels.width, maxImageHeight / pixels.height)
        return CGSize(width: pixels.width * scale, height: pixels.height * scale)
    }

    static func codeText(_ code: String) -> NSAttributedString {
        RowStyle.mono(code.isEmpty ? " " : code, color: AitvarasTokens.Color.Text.primary)
    }

    static var cutNote: NSAttributedString {
        RowStyle.caption("… the rest of this code block is too long to show", color: AitvarasTokens.Color.Text.tertiary)
    }

    /// A drawn formula in a selection: one character that copies as LaTeX.
    static func formula(_ tex: String) -> NSAttributedString {
        NSAttributedString(string: " ", attributes: [.font: RowStyle.bodyFont, .copiesAs: "$$\(tex)$$"])
    }

    static func mathSource(_ tex: String) -> NSAttributedString {
        RowStyle.mono(tex, color: AitvarasTokens.Color.Text.secondary)
    }
}

/// Markdown blocks to transcript parts.
@MainActor
enum MarkdownLayouts {
    /// `offer` makes the Run button of a command the core offers, `picture`
    /// brings a picture from another device.
    static func parts(
        _ markdown: Markdown, color: SwiftUI.Color, offer: ((String) -> RunOffer?)? = nil,
        picture: ((RemotePicture) -> PictureOffer?)? = nil
    ) -> [RowLayout.Part] {
        var parts: [RowLayout.Part] = []
        var previous: MdBlock?
        for block in markdown.blocks {
            var part = part(block, color: color, offer: offer, picture: picture)
            if let previous {
                part.spaceBefore = spacing(after: previous, before: block)
            }
            parts.append(.markdown(part))
            previous = block
        }
        if parts.isEmpty, !markdown.text.isEmpty {
            // Text the parser turned into nothing (only blanks) still shows.
            parts.append(.text(RowStyle.body(markdown.text, color: color)))
        }
        return parts
    }

    /// Extra space above `block` beyond the row's part gap.
    static func spacing(after previous: MdBlock, before block: MdBlock) -> CGFloat {
        let em = Appearance.shared.chatSize
        if case .heading = block.kind {
            return em * CGFloat(AitvarasTokens.ChatRatio.headingSpacing) - RowLayout.partGap
        }
        // Items of one list sit close together.
        if block.marker != nil, previous.depth > 0 { return 0 }
        if block.depth > 0, previous.depth > 0, block.marker == nil { return 0 }
        return max(0, em * CGFloat(AitvarasTokens.ChatRatio.paragraphSpacing) - RowLayout.partGap)
    }

    static func part(
        _ block: MdBlock, color: SwiftUI.Color, offer: ((String) -> RunOffer?)? = nil,
        picture: ((RemotePicture) -> PictureOffer?)? = nil
    ) -> MarkdownPart {
        let content: MarkdownPart.Content = switch block.kind {
        case .paragraph(let spans):
            .text(Inline.attributed(spans, font: RowStyle.bodyFont, color: color))
        case .heading(let level, let spans):
            .text(Inline.attributed(spans, font: headingFont(level), color: color))
        case .code(let language, let code, let cut, let runs):
            .code(code: code, language: language, cut: cut, run: runs ? offer?(code) : nil)
        case .math(let tex):
            .math(tex: tex, rendered: MathImage.render(tex, size: RowStyle.bodyFont.pointSize * 1.1, display: true, color: color))
        case .table(let alignments, let header, let rows):
            .table(TableModel(alignments: alignments, header: header, rows: rows, color: color))
        case .image(let alt, let source, let link):
            switch source {
            case .file(let path, let width, let height):
                .image(alt: alt, file: .init(
                    path: path, pixels: CGSize(width: Int(width), height: Int(height)),
                    link: link.flatMap(URL.init(string:))))
            case .elsewhere(let reference, let width, let height, let bytes, let version, let small):
                .image(alt: alt, file: .init(
                    pixels: CGSize(width: Int(width), height: Int(height)),
                    offer: picture?(RemotePicture(reference: reference, version: version, bytes: bytes, small: small)),
                    link: link.flatMap(URL.init(string:))))
            case .remote(let url):
                // A badge goes where its link goes, not to the picture.
                .text(imageNote(alt: alt, detail: link ?? url, link: link ?? url))
            case .unavailable(let reference, let note):
                .text(imageNote(alt: alt, detail: "\(reference) \(note)", link: nil))
            }
        case .rule:
            .rule
        }
        let marker = block.marker.map { marker -> NSAttributedString in
            let label = switch marker.checked {
            case .some(true): "☑"
            case .some(false): "☐"
            case .none: marker.label
            }
            // The same line height as the text beside it.
            let style = RowStyle.paragraph().mutableCopy() as! NSMutableParagraphStyle
            style.alignment = .right
            return NSAttributedString(string: label, attributes: [
                .font: RowStyle.bodyFont,
                .foregroundColor: NSColor(AitvarasTokens.Color.Text.primary),
                .paragraphStyle: style,
            ])
        }
        return MarkdownPart(
            content: content,
            inset: CGFloat(block.depth) * MarkdownPart.listIndent + CGFloat(block.quote) * MarkdownPart.quoteIndent,
            quote: Int(block.quote),
            marker: marker)
    }

    static func headingFont(_ level: UInt8) -> NSFont {
        let scale: CGFloat = switch level {
        case 1: 1.45
        case 2: 1.25
        case 3: 1.1
        default: 1
        }
        return .systemFont(ofSize: (Appearance.shared.chatSize * scale).rounded(), weight: level <= 3 ? .semibold : .bold)
    }

    /// A picture that isn't drawn: a remote one (never fetched by itself)
    /// or one that can't be read.
    private static func imageNote(alt: String, detail: String, link: String?) -> NSAttributedString {
        let text = NSMutableAttributedString(attributedString: RowStyle.caption(
            "Image" + (alt.isEmpty ? "" : ": \(alt)") + "  ", color: AitvarasTokens.Color.Text.secondary))
        var attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: AitvarasTokens.Text.footnote),
            .foregroundColor: NSColor(AitvarasTokens.Color.Text.tertiary),
        ]
        if let link, let url = URL(string: link) {
            attributes[.link] = url
            attributes[.foregroundColor] = NSColor(AitvarasTokens.Color.Text.link)
        }
        text.append(NSAttributedString(string: detail, attributes: attributes))
        return text
    }
}

/// Spans to attributed text.
@MainActor
enum Inline {
    static func attributed(_ spans: [MdSpan], font: NSFont, color: SwiftUI.Color) -> NSAttributedString {
        let text = NSMutableAttributedString()
        let paragraph = RowStyle.paragraph()
        for span in spans {
            var attributes: [NSAttributedString.Key: Any] = [
                .font: styled(font, bold: span.bold, italic: span.italic),
                .foregroundColor: NSColor(color),
                .paragraphStyle: paragraph,
            ]
            if span.strike { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if let link = span.link, let url = URL(string: link) {
                attributes[.link] = url
                attributes[.foregroundColor] = NSColor(AitvarasTokens.Color.Text.link)
            } else if let file = span.file, let url = FilePreview.link(file) {
                // A file in the chat's folder: Quick Look on click or Space.
                attributes[.link] = url
                attributes[.foregroundColor] = NSColor(AitvarasTokens.Color.Text.link)
            }
            switch span.kind {
            case .text:
                text.append(NSAttributedString(string: span.text, attributes: attributes))
            case .code:
                attributes[.font] = NSFont.monospacedSystemFont(
                    ofSize: font.pointSize * CGFloat(AitvarasTokens.ChatRatio.codeSize), weight: .regular)
                attributes[.backgroundColor] = NSColor(AitvarasTokens.Color.Fill.secondary)
                text.append(NSAttributedString(string: span.text, attributes: attributes))
            case .math:
                if let math = MathImage.render(span.text, size: font.pointSize, display: false, color: color) {
                    let attachment = NSTextAttachment()
                    attachment.image = math.image
                    attributes[.copiesAs] = "$\(span.text)$"
                    attachment.bounds = CGRect(
                        x: 0, y: -math.descent, width: math.size.width, height: math.size.height)
                    let piece = NSMutableAttributedString(attachment: attachment)
                    piece.addAttributes(attributes, range: NSRange(location: 0, length: piece.length))
                    text.append(piece)
                } else {
                    // Never a gap: the source, in mono.
                    attributes[.font] = NSFont.monospacedSystemFont(
                        ofSize: font.pointSize * CGFloat(AitvarasTokens.ChatRatio.codeSize), weight: .regular)
                    text.append(NSAttributedString(string: span.text, attributes: attributes))
                }
            }
        }
        return text
    }

    static func styled(_ font: NSFont, bold: Bool, italic: Bool) -> NSFont {
        var traits: NSFontDescriptor.SymbolicTraits = font.fontDescriptor.symbolicTraits
        if bold { traits.insert(.bold) }
        if italic { traits.insert(.italic) }
        let descriptor = font.fontDescriptor.withSymbolicTraits(traits)
        return NSFont(descriptor: descriptor, size: font.pointSize) ?? font
    }
}

/// LaTeX drawn with SwiftMath (CoreText, no WebView). `render` returns nil
/// for anything it can't draw, and callers then show the source.
@MainActor
final class MathImage {
    let image: NSImage
    let size: CGSize
    let descent: CGFloat

    private init(image: NSImage, size: CGSize, descent: CGFloat) {
        self.image = image
        self.size = size
        self.descent = descent
    }

    /// The size it is drawn at in `width`: scaled down when wider.
    func fitted(width: CGFloat) -> CGSize {
        guard size.width > width, size.width > 0 else { return size }
        let scale = width / size.width
        return CGSize(width: width, height: size.height * scale)
    }

    private struct Key: Hashable {
        let tex: String
        let size: CGFloat
        let display: Bool
        let color: String
    }

    /// Rendered formulas, so measuring and drawing a row parse once.
    private static var cache: [Key: MathImage?] = [:]
    private static let cacheLimit = 512

    /// `color` is resolved each time the image is drawn, so a formula
    /// follows the appearance like the text around it.
    static func render(
        _ tex: String, size: CGFloat, display: Bool, color: SwiftUI.Color = AitvarasTokens.Color.Text.primary
    ) -> MathImage? {
        let key = Key(tex: tex, size: size, display: display, color: String(describing: color))
        if let cached = cache[key] { return cached }
        let made = make(tex, size: size, display: display, color: NSColor(color))
        if cache.count >= cacheLimit { cache.removeAll(keepingCapacity: true) }
        cache[key] = made
        return made
    }

    private static func make(_ tex: String, size: CGFloat, display: Bool, color: NSColor) -> MathImage? {
        let trimmed = tex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let label = MTMathUILabel(frame: NSRect(x: 0, y: 0, width: 100_000, height: 10_000))
        label.displayErrorInline = false
        label.fontSize = size
        label.labelMode = display ? .display : .text
        label.textAlignment = .left
        label.textColor = color
        label.latex = trimmed
        guard label.error == nil, label.mathList != nil else { return nil }
        label.layout()
        guard let measured = label.displayList else { return nil }
        let descent = ceil(measured.descent)
        let bounds = CGSize(width: ceil(measured.width) + 1, height: ceil(measured.ascent) + descent)
        guard bounds.width > 1, bounds.height > 0, bounds.width.isFinite, bounds.height.isFinite else { return nil }
        // Laid out again at its own size: the baseline lands at `descent`.
        label.frame = NSRect(origin: .zero, size: bounds)
        label.layout()
        let image = NSImage(size: bounds, flipped: false) { rect in
            // Resolved under the appearance that is drawing.
            label.textColor = NSColor(cgColor: color.cgColor) ?? color
            label.draw(rect)
            return true
        }
        image.cacheMode = .never
        return MathImage(image: image, size: bounds, descent: descent)
    }
}

/// A table's cells and the widths and heights they take at one width.
@MainActor
final class TableModel {
    struct Layout {
        let columns: [CGFloat]
        let rows: [CGFloat]
        var height: CGFloat { rows.reduce(0, +) + CGFloat(rows.count + 1) }
        var width: CGFloat { columns.reduce(0, +) + CGFloat(columns.count + 1) }
    }

    let alignments: [ColumnAlignment]
    /// Header first.
    let cells: [[NSAttributedString]]
    static let cellPadding = AitvarasTokens.Space.sm
    static let minColumn: CGFloat = 32

    private var cached: (width: CGFloat, layout: Layout)?

    init(alignments: [ColumnAlignment], header: [[MdSpan]], rows: [[[MdSpan]]], color: SwiftUI.Color) {
        self.alignments = alignments
        let bold = NSFont.boldSystemFont(ofSize: RowStyle.bodyFont.pointSize)
        func cell(_ spans: [MdSpan], font: NSFont, column: Int) -> NSAttributedString {
            let text = NSMutableAttributedString(attributedString: Inline.attributed(spans, font: font, color: color))
            let style = NSMutableParagraphStyle()
            style.lineBreakMode = .byWordWrapping
            style.alignment = switch column < alignments.count ? alignments[column] : .natural {
            case .center: .center
            case .right: .right
            case .left, .natural: .natural
            }
            text.addAttribute(.paragraphStyle, value: style, range: NSRange(location: 0, length: text.length))
            return text
        }
        cells = [header.enumerated().map { cell($1, font: bold, column: $0) }]
            + rows.map { $0.enumerated().map { cell($1, font: RowStyle.bodyFont, column: $0) } }
    }

    /// Columns take their natural width when everything fits. Otherwise
    /// each keeps at least its longest word and the rest of the width goes
    /// to the columns that want more, so cells wrap between words. Only
    /// when even the longest words don't fit are words broken.
    func layout(width: CGFloat) -> Layout {
        if let cached, cached.width == width { return cached.layout }
        let count = cells.map(\.count).max() ?? 0
        guard count > 0 else { return Layout(columns: [], rows: []) }
        let available = max(CGFloat(count) * Self.minColumn, width - CGFloat(count + 1))
        let padding = 2 * Self.cellPadding + 1
        var natural = Array(repeating: Self.minColumn, count: count)
        var minimum = Array(repeating: Self.minColumn, count: count)
        for row in cells {
            for (column, text) in row.enumerated() {
                natural[column] = max(natural[column], TextMeasure.width(of: text) + padding)
                minimum[column] = max(minimum[column], ceil(Self.longestWord(text)) + padding)
            }
        }
        let naturalTotal = natural.reduce(0, +)
        let minimumTotal = minimum.reduce(0, +)
        var columns: [CGFloat]
        if naturalTotal <= available {
            columns = natural
        } else if minimumTotal >= available {
            columns = minimum.map { $0 * available / minimumTotal }
        } else {
            let wanted = naturalTotal - minimumTotal
            columns = zip(minimum, natural).map { low, high in
                low + (available - minimumTotal) * (high - low) / max(1, wanted)
            }
        }
        columns = columns.map { floor($0) }
        let rows = cells.map { row in
            row.enumerated().map { column, text in
                TextMeasure.height(of: text, width: max(1, columns[column] - 2 * Self.cellPadding))
            }.max().map { max($0, RowStyle.bodyFont.boundingRectForFont.height) + 2 * Self.cellPadding } ?? 0
        }.map { ceil($0) }
        let layout = Layout(columns: columns, rows: rows)
        cached = (width, layout)
        return layout
    }

    /// The widest run of text without a space in it.
    static func longestWord(_ text: NSAttributedString) -> CGFloat {
        let string = text.string as NSString
        var widest: CGFloat = 0
        var start = 0
        for index in 0...string.length {
            let atEnd = index == string.length
            if atEnd || CharacterSet.whitespacesAndNewlines.contains(
                Unicode.Scalar(string.character(at: index)) ?? " ")
            {
                if index > start {
                    let word = text.attributedSubstring(from: NSRange(location: start, length: index - start))
                    widest = max(widest, TextMeasure.width(of: word))
                }
                start = index + 1
            }
        }
        return widest
    }
}
