import AppKit

/// Text selection across the transcript (T1). Each row draws its text in
/// its own fields, and AppKit selects inside one field at a time, so a drag
/// from one message into the next stopped at the first one's edge. The
/// table takes a plain click-drag on text itself, highlights every field the
/// drag covers and copies them in order. Links, double and triple clicks and
/// clicks with modifiers still go to the field.
@MainActor
final class TranscriptSelection {
    /// A place in the text: the row's `seq`, the field's place in the row,
    /// a character in the field.
    struct Position: Equatable {
        var seq: UInt64
        var field: Int
        var index: Int
    }

    private(set) var anchor: Position?
    private(set) var focus: Position?
    /// The selected text of each field the drag reached, kept for rows
    /// that scroll out of view before Copy.
    private var cached: [UInt64: [Int: String]] = [:]
    private var highlighted: [(field: WeakField, original: NSAttributedString)] = []

    var isEmpty: Bool { anchor == nil || anchor == focus }

    func start(at position: Position) {
        clear()
        anchor = position
        focus = position
    }

    func extend(to position: Position) { focus = position }

    func clear() {
        restore()
        anchor = nil
        focus = nil
        cached = [:]
    }

    /// The selection in reading order, by the rows' order in `rowIndex`.
    func ordered(rowIndex: (UInt64) -> Int?) -> (Position, Position)? {
        guard let anchor, let focus, let a = rowIndex(anchor.seq), let f = rowIndex(focus.seq) else { return nil }
        let anchorFirst = (a, anchor.field, anchor.index) <= (f, focus.field, focus.index)
        return anchorFirst ? (anchor, focus) : (focus, anchor)
    }

    /// Highlights `fields` (the visible ones, in order per row).
    func apply(_ rows: [(seq: UInt64, row: Int, fields: [NSTextField])], rowIndex: (UInt64) -> Int?) {
        restore()
        guard let (start, end) = ordered(rowIndex: rowIndex),
              let startRow = rowIndex(start.seq), let endRow = rowIndex(end.seq) else { return }
        for entry in rows {
            for (ordinal, field) in entry.fields.enumerated() {
                let text = field.attributedStringValue
                guard let range = Self.range(
                    row: entry.row, field: ordinal, length: text.length,
                    start: (startRow, start), end: (endRow, end)), range.length > 0
                else {
                    cached[entry.seq]?[ordinal] = nil
                    continue
                }
                cached[entry.seq, default: [:]][ordinal] = (text.string as NSString).substring(with: range)
                let marked = NSMutableAttributedString(attributedString: text)
                marked.addAttribute(.backgroundColor, value: NSColor.selectedTextBackgroundColor, range: range)
                highlighted.append((WeakField(field), text))
                field.attributedStringValue = marked
            }
        }
    }

    /// The selected part of a field, or nil when it's outside.
    static func range(
        row: Int, field: Int, length: Int, start: (Int, Position), end: (Int, Position)
    ) -> NSRange? {
        let here = (row, field)
        let first = (start.0, start.1.field)
        let last = (end.0, end.1.field)
        guard here >= first, here <= last else { return nil }
        let from = here == first ? min(start.1.index, length) : 0
        let to = here == last ? min(end.1.index, length) : length
        return to > from ? NSRange(location: from, length: to - from) : nil
    }

    /// The text to copy: visible fields as highlighted, rows out of view
    /// from what the drag saw or, for rows wholly inside, their own text.
    func text(
        rows: [UInt64], rowIndex: (UInt64) -> Int?, whole: (UInt64) -> String?
    ) -> String {
        guard let (start, end) = ordered(rowIndex: rowIndex) else { return "" }
        var parts: [String] = []
        for seq in rows {
            if let fields = cached[seq], !fields.isEmpty {
                parts.append(fields.keys.sorted().compactMap { fields[$0] }.joined(separator: "\n"))
            } else if seq != start.seq, seq != end.seq, let text = whole(seq), !text.isEmpty {
                parts.append(text)
            }
        }
        return parts.joined(separator: "\n\n")
    }

    private func restore() {
        for entry in highlighted {
            entry.field.value?.attributedStringValue = entry.original
        }
        highlighted = []
    }

    /// The character at `point` (in the field's coordinates), between
    /// characters as a caret would land.
    static func index(in field: NSTextField, at point: NSPoint) -> Int {
        let text = field.attributedStringValue
        guard text.length > 0 else { return 0 }
        let inset: CGFloat = 2
        let storage = NSTextStorage(attributedString: text)
        let layout = NSLayoutManager()
        storage.addLayoutManager(layout)
        let wraps = field.cell?.wraps ?? false
        let container = NSTextContainer(size: NSSize(
            width: wraps ? max(1, field.bounds.width - 2 * inset) : .greatestFiniteMagnitude,
            height: .greatestFiniteMagnitude))
        layout.addTextContainer(container)
        layout.ensureLayout(for: container)
        let y = field.isFlipped ? point.y : field.bounds.height - point.y
        let used = layout.usedRect(for: container)
        if y < 0 { return 0 }
        if y > used.maxY { return text.length }
        var fraction: CGFloat = 0
        let glyph = layout.glyphIndex(
            for: NSPoint(x: point.x - inset, y: y), in: container, fractionOfDistanceThroughGlyph: &fraction)
        var index = layout.characterIndexForGlyph(at: glyph)
        if fraction > 0.5 { index += 1 }
        return min(max(0, index), text.length)
    }

    /// Whether a link is under `point` (in the field's coordinates).
    static func hasLink(in field: NSTextField, at point: NSPoint) -> Bool {
        let text = field.attributedStringValue
        let index = Self.index(in: field, at: point)
        for candidate in [index, index - 1] where candidate >= 0 && candidate < text.length {
            if text.attribute(.link, at: candidate, effectiveRange: nil) != nil { return true }
        }
        return false
    }
}

private final class WeakField {
    weak var value: NSTextField?
    init(_ value: NSTextField) { self.value = value }
}

extension RowLayout {
    /// The row's text, for copying a row that isn't on screen.
    var plainText: String {
        parts.compactMap { part -> String? in
            switch part {
            case .text(let text): text.string
            case .line(let line): line.text.string
            case .markdown(let part):
                switch part.content {
                case .text(let text): (part.marker.map { $0.string + " " } ?? "") + text.string
                case .code(let code, _, _): code
                case .math(let tex, _): tex
                case .table, .image, .rule: nil
                }
            case .buttons, .card, .attachments: nil
            }
        }
        .joined(separator: "\n")
    }
}
