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
    /// At the trailing edge instead, counting up from `since`:
    /// "Reviewing, quick check  0:03".
    var ticking: Ticking?
    /// A plain button after the text, such as a memory line's Undo.
    var button: RowButton?
    /// Another after it, such as Open beside Show.
    var second: RowButton?
    /// Opens the chat a `ChatNameLink` in the text names.
    var openChat: ((String) -> Void)?

    struct Ticking: Equatable {
        var words: String
        var since: Date

        @MainActor func text(at date: Date) -> String {
            words + "  " + TurnPanelModel.minutes(date.timeIntervalSince(since))
        }

        /// Room for the longest it gets in practice.
        @MainActor var width: CGFloat {
            TextMeasure.width(of: NSAttributedString(string: words + "  00:00", attributes: [
                .font: NSFont.systemFont(ofSize: AitvarasTokens.Text.footnote),
            ]))
        }
    }

    static let minHeight: CGFloat = 22
    static let glyphWidth = AitvarasTokens.Icon.frameSm
    static let gap = AitvarasTokens.Space.sm

    func height(width: CGFloat) -> CGFloat {
        guard wraps else { return Self.minHeight }
        return max(Self.minHeight, TextMeasure.height(of: text, width: textWidth(width)))
    }

    func textWidth(_ width: CGFloat) -> CGFloat {
        let used = Self.glyphWidth + Self.gap + (trailing.map { TextMeasure.width(of: $0) + Self.gap } ?? 0)
            + (ticking.map { $0.width + Self.gap } ?? 0)
            + (button.map { Self.buttonWidth($0.title) + Self.gap } ?? 0)
            + (second.map { Self.buttonWidth($0.title) + Self.gap } ?? 0)
        return max(20, width - used)
    }

    /// A line's button: its title in the link color, no bezel.
    static func buttonTitle(_ title: String) -> NSAttributedString {
        NSAttributedString(string: title, attributes: [
            .font: NSFont.systemFont(ofSize: AitvarasTokens.Text.footnote, weight: .medium),
            .foregroundColor: NSColor(AitvarasTokens.Color.Text.link),
        ])
    }

    /// The width a line's button takes; the same the view lays it out at.
    static func buttonWidth(_ title: String) -> CGFloat {
        ceil(TextMeasure.width(of: buttonTitle(title)) + 2 * AitvarasTokens.Space.xs)
    }

    /// "**Bash** cargo test", the target in mono. `files` are the files
    /// the call names, as the core gives them where they are on this Mac:
    /// one makes the whole target its link, several each their own name.
    /// The link holds the call's path, not the shortened target.
    static func tool(_ name: String, _ target: String, files: [String] = []) -> NSAttributedString {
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
            let shown = target as NSString
            let start = text.length - shown.length
            if files.count == 1 {
                FilePreview.mark(text, range: NSRange(location: start, length: shown.length), path: files[0])
            } else {
                var from = 0
                for file in files {
                    let found = shown.range(of: file, range: NSRange(location: from, length: shown.length - from))
                    guard found.location != NSNotFound else { continue }
                    FilePreview.mark(text, range: NSRange(location: start + found.location, length: found.length), path: file)
                    from = found.location + found.length
                }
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
    private let ticking: NSView?
    private let button: NSButton?
    private let second: NSButton?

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
            let field = FileLinkField(labelWithAttributedString: line.text)
            field.openChat = line.openChat
            label = field
            label.lineBreakMode = .byTruncatingTail
            label.isSelectable = true
            label.allowsEditingTextAttributes = true
            label.toolTip = line.text.string
        }
        trailing = line.trailing.map { NSTextField(labelWithAttributedString: $0) }
        ticking = line.ticking.map { NSHostingView(rootView: TickingNote(ticking: $0)) }
        func make(_ spec: RowButton) -> NSButton {
            let button = NSButton(title: spec.title, target: nil, action: nil)
            button.isBordered = false
            button.attributedTitle = QuietLine.buttonTitle(spec.title)
            button.setAccessibilityLabel(spec.title)
            return button
        }
        button = line.button.map(make)
        second = line.second.map(make)
        super.init(frame: .zero)
        addSubview(mark)
        addSubview(label)
        if let trailing { addSubview(trailing) }
        if let ticking { addSubview(ticking) }
        if let button {
            button.target = self
            button.action = #selector(pressed)
            addSubview(button)
        }
        if let second {
            second.target = self
            second.action = #selector(pressedSecond)
            addSubview(second)
        }
    }

    @objc private func pressedSecond() { line.second?.action() }

    @objc private func pressed() {
        // Once: the line changes when the core has the answer.
        button?.isEnabled = false
        line.button?.action()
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
            width: line.trailing == nil && line.ticking == nil && line.button == nil && line.second == nil
                ? width : min(width, TextMeasure.width(of: line.text)),
            height: height)
        if let ticking, let note = line.ticking {
            let height = ceil(ticking.fittingSize.height)
            ticking.frame = NSRect(
                // Whole points: hosted text at a fractional origin is drawn soft.
                x: ceil(label.frame.maxX + QuietLine.gap), y: floor((QuietLine.minHeight - height) / 2),
                width: ceil(note.width), height: height)
        }
        var next = label.frame.maxX + QuietLine.gap
        if let trailing {
            let size = NSSize(
                width: TextMeasure.width(of: trailing.attributedStringValue), height: ceil(trailing.intrinsicContentSize.height))
            trailing.frame = NSRect(
                x: next, y: (QuietLine.minHeight - size.height) / 2,
                width: size.width, height: size.height)
            next = trailing.frame.maxX + QuietLine.gap
        }
        if let button, let spec = line.button {
            let height = min(QuietLine.minHeight, ceil(button.intrinsicContentSize.height))
            button.frame = NSRect(
                x: ceil(next), y: floor((QuietLine.minHeight - height) / 2),
                width: QuietLine.buttonWidth(spec.title), height: height)
            next = button.frame.maxX + QuietLine.gap
        }
        if let second, let spec = line.second {
            let height = min(QuietLine.minHeight, ceil(second.intrinsicContentSize.height))
            second.frame = NSRect(
                x: ceil(next), y: floor((QuietLine.minHeight - height) / 2),
                width: QuietLine.buttonWidth(spec.title), height: height)
        }
    }
}

/// A quiet note whose time counts up each second.
private struct TickingNote: View {
    let ticking: QuietLine.Ticking

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            Text(verbatim: ticking.text(at: context.date))
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .monospacedDigit()
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .combine)
    }
}
