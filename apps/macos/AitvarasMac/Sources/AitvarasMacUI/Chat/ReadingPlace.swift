import AppKit

/// Where in a row the user reads: a character of its text, so the line it is
/// on can stay where it is while the text wraps anew (chat.md, "Following").
/// Worked out from the `RowLayout`, not from views, which may be on their
/// way from one width to the other.
struct ReadingPlace: Equatable {
    /// `nil`: below the parts, in the activity panel, counted from the row's end.
    let part: Int?
    /// The first character of the line; `nil` for what isn't text.
    let character: Int?
    /// From the line's top, or the part's, down to the place.
    let offset: CGFloat
    /// How high the part was, for one that isn't text.
    var height: CGFloat = 0
}

extension RowLayout {
    /// The place `y` points below the row's top, in a table of `width`.
    func place(at y: CGFloat, width: CGFloat) -> ReadingPlace {
        let frames = partFrames(width: width)
        guard let last = frames.last, y < last.maxY || panel == nil else {
            return ReadingPlace(part: nil, character: nil, offset: y - height(width: width))
        }
        let index = frames.lastIndex { $0.minY <= y } ?? 0
        let frame = frames[index]
        guard let text = wrappedText(of: index, width: frame.width) else {
            return ReadingPlace(part: index, character: nil, offset: y - frame.minY, height: frame.height)
        }
        let line = TextLines(text.string, width: text.width).line(at: y - frame.minY - text.top)
        return ReadingPlace(part: index, character: line.character, offset: y - frame.minY - text.top - line.top)
    }

    /// How far below the row's top `place` is, in a table of `width`.
    func top(of place: ReadingPlace, width: CGFloat) -> CGFloat {
        let frames = partFrames(width: width)
        guard let part = place.part, frames.indices.contains(part) else { return height(width: width) + place.offset }
        let frame = frames[part]
        guard let character = place.character, let text = wrappedText(of: part, width: frame.width) else {
            // Below a table or a picture it stays that far below; in one it
            // stays in it, though it may be lower now.
            return place.offset > place.height
                ? frame.maxY + place.offset - place.height
                : frame.minY + min(place.offset, frame.height)
        }
        return frame.minY + text.top + TextLines(text.string, width: text.width).top(of: character) + place.offset
    }

    /// Where the row view puts each part.
    private func partFrames(width: CGFloat) -> [NSRect] {
        let content = contentWidth(in: width)
        var y = rowPadding + padding.height
        if case .bubble = style { y -= RowStyle.extraLeading / 2 }
        return parts.indices.map { index in
            let inner = content - inset(of: index)
            let height = height(of: parts[index], width: inner)
            defer { y += height + Self.partGap }
            return NSRect(x: 0, y: y, width: inner, height: height)
        }
    }

    /// The text of a part that wraps, its width and where it starts.
    private func wrappedText(of index: Int, width: CGFloat) -> (string: NSAttributedString, width: CGFloat, top: CGFloat)? {
        switch parts[index] {
        case .text(let text) where text.length > 0: (text, width, 0)
        case .markdown(let part):
            switch part.content {
            case .text(let text) where text.length > 0:
                (text, part.contentWidth(width), part.spaceBefore)
            case .code(let code, _, _, _) where !code.isEmpty:
                (MarkdownPart.codeText(code), part.contentWidth(width) - 2 * MarkdownPart.codePadding,
                 part.spaceBefore + MarkdownPart.codeHeader + MarkdownPart.codePadding)
            default: nil
            }
        default: nil
        }
    }
}

/// The lines a text field of `width` wraps its text into.
@MainActor
struct TextLines {
    /// What a field keeps free on each side.
    static let inset: CGFloat = 2

    private let storage: NSTextStorage
    private let manager = NSLayoutManager()

    init(_ text: NSAttributedString, width: CGFloat) {
        storage = NSTextStorage(attributedString: text)
        storage.addLayoutManager(manager)
        let container = NSTextContainer(
            size: NSSize(width: max(1, width - 2 * Self.inset), height: .greatestFiniteMagnitude))
        container.lineFragmentPadding = 0
        manager.addTextContainer(container)
        manager.ensureLayout(for: container)
    }

    /// The line at `y`, or the nearest: its first character and its top.
    func line(at y: CGFloat) -> (character: Int, top: CGFloat) {
        let glyph = manager.glyphIndex(for: NSPoint(x: 0, y: max(0, y)), in: manager.textContainers[0])
        var glyphs = NSRange()
        let line = manager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: &glyphs)
        return (manager.characterIndexForGlyph(at: glyphs.location), line.minY)
    }

    /// The top of the line `character` is on.
    func top(of character: Int) -> CGFloat {
        let glyph = manager.glyphIndexForCharacter(at: min(character, storage.length - 1))
        return manager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil).minY
    }
}
