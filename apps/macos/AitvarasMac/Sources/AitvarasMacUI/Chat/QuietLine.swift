import AitvarasTokens
import AppKit
import SwiftUI

/// A row that stays quiet: a glyph and one line of secondary text
/// (transcript-and-cards.md, "Quiet rows").
@MainActor
struct QuietLine {
    enum Mark {
        case symbol(String, SwiftUI.Color)
        /// The running dot.
        case running
    }

    var mark: Mark
    var text: NSAttributedString
    /// Tools show one line, cut at the end; notes show all their text.
    var wraps = false
    /// At the trailing edge, such as "Failed".
    var trailing: NSAttributedString?

    static let minHeight: CGFloat = 22
    static let glyphWidth = AitvarasTokens.Icon.frameSm
    static let gap = AitvarasTokens.Space.sm

    func height(width: CGFloat) -> CGFloat {
        guard wraps else { return Self.minHeight }
        return max(Self.minHeight, TextMeasure.height(of: text, width: textWidth(width)))
    }

    func textWidth(_ width: CGFloat) -> CGFloat {
        let used = Self.glyphWidth + Self.gap + (trailing.map { TextMeasure.width(of: $0) + Self.gap } ?? 0)
        return max(20, width - used)
    }

    /// "**Bash** cargo test", the target in mono. With `file`, the target
    /// is a path that previews on click or Space.
    static func tool(_ name: String, _ target: String, file: Bool = false) -> NSAttributedString {
        let size = AitvarasTokens.Text.footnote
        let text = NSMutableAttributedString(string: name, attributes: [
            .font: NSFont.systemFont(ofSize: size, weight: .medium),
            .foregroundColor: NSColor(AitvarasTokens.Color.Text.primary),
        ])
        if !target.isEmpty {
            text.append(NSAttributedString(string: "  " + target, attributes: [
                .font: NSFont.monospacedSystemFont(ofSize: size, weight: .regular),
                .foregroundColor: NSColor(AitvarasTokens.Color.Text.secondary),
            ]))
            if file {
                FilePreview.mark(
                    text, range: NSRange(location: text.length - (target as NSString).length, length: (target as NSString).length),
                    path: target)
            }
        }
        return text
    }
}

final class QuietLineView: NSView {
    private let line: QuietLine
    private let mark: NSView
    private let label: NSTextField
    private let trailing: NSTextField?

    override var isFlipped: Bool { true }

    init(_ line: QuietLine) {
        self.line = line
        switch line.mark {
        case .symbol(let name, let color):
            let image = NSImageView()
            image.image = NSImage(systemSymbolName: name, accessibilityDescription: nil)
            image.symbolConfiguration = .init(pointSize: 12, weight: .regular)
            image.contentTintColor = NSColor(color)
            mark = image
        case .running:
            mark = NSHostingView(rootView: StateDot(state: .running))
        }
        if line.wraps {
            label = TranscriptRowView.label(line.text)
        } else {
            label = FileLinkField(labelWithAttributedString: line.text)
            label.lineBreakMode = .byTruncatingTail
            label.isSelectable = true
            label.allowsEditingTextAttributes = true
            label.toolTip = line.text.string
        }
        trailing = line.trailing.map { NSTextField(labelWithAttributedString: $0) }
        super.init(frame: .zero)
        addSubview(mark)
        addSubview(label)
        if let trailing { addSubview(trailing) }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func layout() {
        super.layout()
        let x = QuietLine.glyphWidth + QuietLine.gap
        let dot: CGFloat = if case .running = line.mark { AitvarasTokens.Icon.badge } else { QuietLine.glyphWidth }
        mark.frame = NSRect(
            x: (QuietLine.glyphWidth - dot) / 2, y: (QuietLine.minHeight - dot) / 2, width: dot, height: dot)
        let width = line.textWidth(bounds.width)
        let height = line.wraps
            ? TextMeasure.height(of: line.text, width: width) : min(bounds.height, ceil(label.intrinsicContentSize.height))
        // One line sits on the glyph's center; more start there too.
        label.frame = NSRect(
            x: x, y: max(0, (bounds.height - height) / 2),
            width: line.trailing == nil ? width : min(width, TextMeasure.width(of: line.text)), height: height)
        if let trailing {
            let size = NSSize(
                width: TextMeasure.width(of: trailing.attributedStringValue), height: ceil(trailing.intrinsicContentSize.height))
            trailing.frame = NSRect(
                x: label.frame.maxX + QuietLine.gap, y: (QuietLine.minHeight - size.height) / 2,
                width: size.width, height: size.height)
        }
    }
}
