import AppKit

/// Text selection across the transcript (T1). Each row draws its text in
/// fields of its own, and AppKit selects inside one field at a time, so the
/// table selects instead: it highlights every field between the two ends and
/// copies their text from the rows' layouts, whether they're on screen or
/// not. Positions survive scrolling, streaming and redrawn rows.
@MainActor
final class TranscriptSelection {
    /// A place in the text: the row's `seq` (rows are in that order), the
    /// field's place in the row, a character in the field.
    struct Position: Equatable, Comparable {
        var seq: UInt64
        var field: Int
        var index: Int

        static func < (a: Position, b: Position) -> Bool {
            (a.seq, a.field, a.index) < (b.seq, b.field, b.index)
        }
    }

    /// How far a drag selects at once: after a double click, words.
    enum Unit { case character, word, field }

    /// A field's text and what separates it from the field before it.
    struct Field {
        var text: NSAttributedString
        var before = "\n"
    }

    /// Where the drag began: one place, or a whole word or field.
    private var origin: (start: Position, end: Position)?
    private var focus: (start: Position, end: Position)?
    /// The selected rows that left the window, for Copy.
    private var kept: [UInt64: [Field]] = [:]
    private var highlighted: [ObjectIdentifier: Highlight] = [:]

    private struct Highlight {
        weak var field: NSTextField?
        let range: NSRange
        let original: NSAttributedString
        let marked: NSAttributedString
    }

    /// The selection's ends, in reading order.
    var ends: (start: Position, end: Position)? {
        guard let origin, let focus else { return nil }
        let start = min(origin.start, focus.start), end = max(origin.end, focus.end)
        return start < end ? (start, end) : nil
    }

    var isEmpty: Bool { ends == nil }

    func start(at start: Position, to end: Position? = nil) {
        clear()
        origin = (start, end ?? start)
        focus = origin
    }

    func extend(to start: Position, _ end: Position? = nil) {
        focus = (start, end ?? start)
    }

    /// ⇧ click: the end nearest to the click moves there.
    func move(to position: Position) {
        guard let ends else { return start(at: position) }
        let fixed = position < ends.start ? ends.end : ends.start
        origin = (fixed, fixed)
        focus = (position, position)
    }

    func clear() {
        restore()
        origin = nil
        focus = nil
        kept = [:]
    }

    func covers(_ seq: UInt64) -> Bool {
        ends.map { $0.start.seq <= seq && seq <= $0.end.seq } ?? false
    }

    /// Keeps the text of a selected row that leaves the window.
    func keep(_ seq: UInt64, _ fields: [Field]) {
        if covers(seq) { kept[seq] = fields }
    }

    /// Highlights the selected part of `rows`' fields (the visible ones, in
    /// order) and nothing else. Cheap when nothing changed.
    func apply(_ rows: [(seq: UInt64, fields: [NSTextField])]) {
        var wanted: [ObjectIdentifier: Highlight] = [:]
        if let ends {
            for row in rows {
                for (ordinal, field) in row.fields.enumerated() {
                    let id = ObjectIdentifier(field)
                    let shown = field.attributedStringValue
                    let old = highlighted[id].flatMap { $0.field === field && $0.marked.isEqual(to: shown) ? $0 : nil }
                    let text = old?.original ?? shown
                    guard let range = Self.range(seq: row.seq, field: ordinal, length: text.length, ends: ends)
                    else { continue }
                    if let old, old.range == range {
                        wanted[id] = old
                        continue
                    }
                    let marked = NSMutableAttributedString(attributedString: text)
                    marked.addAttribute(.backgroundColor, value: NSColor.selectedTextBackgroundColor, range: range)
                    field.attributedStringValue = marked
                    // As the field gives it back, to know it again.
                    wanted[id] = Highlight(
                        field: field, range: range, original: text, marked: field.attributedStringValue)
                }
            }
        }
        for (id, old) in highlighted where wanted[id] == nil { Self.restore(old) }
        highlighted = wanted
    }

    /// The selected part of a field, or nil when it's outside.
    static func range(
        seq: UInt64, field: Int, length: Int, ends: (start: Position, end: Position)
    ) -> NSRange? {
        let here = (seq, field)
        let first = (ends.start.seq, ends.start.field)
        let last = (ends.end.seq, ends.end.field)
        guard here >= first, here <= last else { return nil }
        let from = here == first ? min(ends.start.index, length) : 0
        let to = here == last ? min(ends.end.index, length) : length
        return to > from ? NSRange(location: from, length: to - from) : nil
    }

    /// The text to copy. `fields` gives the text of a row in the window.
    func text(fields: (UInt64) -> [Field]?) -> String {
        guard let ends else { return "" }
        var text = ""
        for seq in ends.start.seq...ends.end.seq {
            var row = ""
            for (ordinal, field) in (fields(seq) ?? kept[seq] ?? []).enumerated() {
                guard let range = Self.range(seq: seq, field: ordinal, length: field.text.length, ends: ends)
                else { continue }
                if !row.isEmpty { row += field.before }
                row += Self.plain(field.text.attributedSubstring(from: range))
            }
            guard !row.isEmpty else { continue }
            if !text.isEmpty { text += "\n\n" }
            text += row
        }
        return text
    }

    /// Drawn formulas copy as their LaTeX.
    static func plain(_ text: NSAttributedString) -> String {
        var plain = ""
        text.enumerateAttribute(.copiesAs, in: NSRange(location: 0, length: text.length)) { source, range, _ in
            plain += source as? String ?? (text.string as NSString).substring(with: range)
        }
        return plain
    }

    private func restore() {
        highlighted.values.forEach(Self.restore)
        highlighted = [:]
    }

    private static func restore(_ highlight: Highlight) {
        // Not over text the field got in the meantime.
        guard let field = highlight.field, highlight.marked.isEqual(to: field.attributedStringValue) else { return }
        field.attributedStringValue = highlight.original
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
        container.lineFragmentPadding = 0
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

    /// The link under `point` (in the field's coordinates).
    static func link(in field: NSTextField, at point: NSPoint) -> Any? {
        guard field.bounds.contains(point) else { return nil }
        let text = field.attributedStringValue
        let index = Self.index(in: field, at: point)
        return [index, index - 1].lazy
            .filter { $0 >= 0 && $0 < text.length }
            .compactMap { text.attribute(.link, at: $0, effectiveRange: nil) }
            .first
    }
}

extension NSAttributedString.Key {
    /// What a drawn piece, such as a formula, is as text.
    static let copiesAs = NSAttributedString.Key("AitvarasCopiesAs")
}

extension RowLayout {
    /// The row's text as its view draws it: one entry per selectable field,
    /// in the view's order.
    var fields: [TranscriptSelection.Field] {
        typealias Field = TranscriptSelection.Field
        return parts.enumerated().flatMap { index, part -> [Field] in
            switch part {
            case .text(let text): return [Field(text: text)]
            case .line(let line): return [Field(text: line.text)]
            case .markdown(let part):
                // Paragraphs are apart; the items of a list aren't.
                let gap = index > 0 && part.spaceBefore > 0 ? "\n\n" : "\n"
                var fields: [Field]
                switch part.content {
                case .text(let text): fields = [Field(text: text)]
                case .code(let code, _, _): fields = [Field(text: MarkdownPart.codeText(code))]
                case .math(let tex, nil): fields = [Field(text: MarkdownPart.mathSource(tex))]
                case .math(let tex, _): fields = [Field(text: MarkdownPart.formula(tex))]
                case .table(let table):
                    fields = table.cells.flatMap { row in
                        row.enumerated().map { Field(text: $1, before: $0 == 0 ? "\n" : "\t") }
                    }
                case .image, .rule: fields = []
                }
                if let marker = part.marker {
                    if !fields.isEmpty { fields[0].before = " " }
                    fields.insert(Field(text: marker), at: 0)
                }
                if !fields.isEmpty { fields[0].before = gap }
                return fields
            case .buttons, .card, .attachments: return []
            }
        }
    }
}
