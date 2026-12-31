import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// How much of a streaming answer shows (chat.md, "Streaming answers").
///
/// Agents send text in bursts: a sentence at once, then nothing. The reveal
/// moves a frontier through the text at a smoothed pace instead: fast while
/// it is far behind, never slower than `minimumRate`, so it stays about
/// `lag` behind what arrived. Characters fade in over `fade` units behind
/// the frontier; the frontier runs `fade` past the end so the last ones
/// become opaque too. Pure, so tests drive it frame by frame.
struct StreamReveal: Equatable {
    /// Units a character takes to fade in.
    static let fade = 24.0
    /// Time constant of the catch-up, in seconds.
    static let lag = 0.18
    /// Slowest pace, units per second.
    static let minimumRate = 120.0
    /// Time to finish once the text is complete.
    static let finishTime = 0.3

    private(set) var frontier = 0.0
    /// Units that have arrived.
    var available = 0 {
        didSet { frontier = min(frontier, end) }
    }
    /// Set once the text is complete: the rest shows within `finishTime`.
    private(set) var finishRate: Double?

    var end: Double { Double(available) + Self.fade }
    var isDone: Bool { frontier >= end }

    mutating func advance(by seconds: Double) {
        let backlog = end - frontier
        guard backlog > 0, seconds > 0 else { return }
        var rate = max(Self.minimumRate, backlog / Self.lag)
        if let finishRate { rate = max(rate, finishRate) }
        frontier = min(end, frontier + rate * seconds)
    }

    mutating func finish() {
        guard finishRate == nil else { return }
        finishRate = max(Self.minimumRate, (end - frontier) / Self.finishTime)
    }

    mutating func showAll() {
        frontier = end
    }
}

/// A streaming answer as transcript parts: one part per block, measured
/// once per width when it is final, and the parts at the frontier rebuilt
/// as it moves. Its height adds up like `RowLayout.height`, so the row
/// that replaces it when the message is stored has the same height.
@MainActor
final class StreamingAnswer {
    struct Visible {
        let index: Int
        let part: MarkdownPart
        /// Shown whole: its view and height can be kept.
        let whole: Bool
    }

    private(set) var blocks: [MdBlock] = []
    private var parts: [MarkdownPart] = []
    private var units: [Int] = []
    private var starts: [Int] = []
    /// Bumped whenever parts are rebuilt, for view reuse.
    private var versions: [Int] = []
    /// Shared by every answer: a row view recycled from another answer
    /// must never find a key it knows.
    private static var nextVersion = 0
    private var heights: [Int: CGFloat] = [:]
    private var heightWidth: CGFloat = 0
    var color: SwiftUI.Color
    var reveal = StreamReveal()
    /// Part measurements so far (cache misses), for the budget tests.
    private(set) var measurements = 0

    init(color: SwiftUI.Color) {
        self.color = color
    }

    /// Replaces every block, keeping the frontier.
    func replace(_ blocks: [MdBlock]) {
        rebuild(from: 0, blocks: blocks)
    }

    /// Finished blocks plus a new tail: only the parts from the old tail on
    /// are built again.
    func grow(committed: Int, added: [MdBlock], tail: [MdBlock]) {
        rebuild(from: committed, blocks: Array(blocks.prefix(committed)) + added + tail)
    }

    /// Builds every part again in the current chat text size (⌘+ / ⌘−),
    /// keeping how far the text has appeared.
    func rebuildInCurrentSize() {
        let all = blocks
        blocks = []
        parts = []
        units = []
        starts = []
        versions = []
        heights = [:]
        rebuild(from: 0, blocks: all)
    }

    private func rebuild(from first: Int, blocks new: [MdBlock]) {
        // Blocks before `first` are the same by the protocol; the tail
        // often is too (a block that just finished).
        var same = min(first, blocks.count, new.count)
        while same < min(blocks.count, new.count), blocks[same] == new[same] { same += 1 }
        blocks = new
        parts.removeSubrange(same...)
        units.removeSubrange(same...)
        starts.removeSubrange(same...)
        versions.removeSubrange(same...)
        heights = heights.filter { $0.key < same }
        for index in same..<blocks.count {
            var part = MarkdownLayouts.part(blocks[index], color: color)
            if index > 0 {
                part.spaceBefore = MarkdownLayouts.spacing(after: blocks[index - 1], before: blocks[index])
            }
            starts.append((starts.last ?? 0) + (units.last ?? 0))
            parts.append(part)
            units.append(Self.units(of: blocks[index], part: part))
            Self.nextVersion += 1
            versions.append(Self.nextVersion)
        }
        reveal.available = (starts.last ?? 0) + (units.last ?? 0)
    }

    /// The parts that show at the frontier.
    func visible() -> [Visible] {
        var shown: [Visible] = []
        for index in parts.indices {
            let progress = reveal.frontier - Double(starts[index])
            guard progress > 0 else { break }
            if progress >= Double(units[index]) + StreamReveal.fade {
                shown.append(Visible(index: index, part: parts[index], whole: true))
            } else {
                shown.append(Visible(index: index, part: partial(index, progress: progress), whole: false))
            }
        }
        return shown
    }

    /// Keys for view reuse: a whole part keeps its view until rebuilt.
    func key(_ visible: Visible) -> String? {
        visible.whole ? "\(versions[visible.index])" : nil
    }

    func layout() -> (layout: RowLayout, keys: [String?], shown: [Visible]) {
        let shown = visible()
        return (RowLayout(parts: shown.map { .markdown($0.part) }), shown.map(key), shown)
    }

    /// The parts' heights in a table of `width`, whole parts from the cache.
    func heights(of shown: [Visible], width: CGFloat) -> [CGFloat] {
        if width != heightWidth {
            heights.removeAll()
            heightWidth = width
        }
        let content = RowLayout(parts: []).contentWidth(in: width)
        return shown.map { visible in
            if visible.whole, let height = heights[visible.index] { return height }
            measurements += 1
            let height = visible.part.height(width: content)
            if visible.whole { heights[visible.index] = height }
            return height
        }
    }

    /// The row's height: `RowLayout.height` of the visible parts.
    func height(width: CGFloat) -> CGFloat {
        let shown = visible()
        let parts = heights(of: shown, width: width)
        let total = parts.reduce(0, +) + CGFloat(max(0, parts.count - 1)) * RowLayout.partGap
        return ceil(total + 2 * RowLayout(parts: []).rowPadding)
    }

    // MARK: Partial parts

    /// The part at `progress` units into it: text up to the end of the word
    /// being written (so words never jump to the next line), with
    /// characters fading in; code by lines, tables by rows; the rest whole,
    /// fading in.
    private func partial(_ index: Int, progress: Double) -> MarkdownPart {
        var part = parts[index]
        let fade = StreamReveal.fade
        switch (part.content, blocks[index].kind) {
        case (.text(let text), _):
            part.content = .text(Self.revealed(text, progress: progress))
        case (.code, .code(let language, let code, let cut, _)):
            let shown = Self.lines(code, upTo: Int(progress))
            var block = blocks[index]
            block.kind = .code(language: language, code: shown, cut: cut && shown.count == code.count, runs: false)
            part.content = MarkdownLayouts.part(block, color: color).content
            part.opacity = min(1, progress / fade)
        case (.table, .table(let alignments, let header, let rows)):
            var shownRows = 0
            var start = Self.rowUnits(header)
            for row in rows {
                guard progress > Double(start) else { break }
                shownRows += 1
                start += Self.rowUnits(row)
            }
            var block = blocks[index]
            block.kind = .table(alignments: alignments, header: header, rows: Array(rows.prefix(shownRows)))
            part.content = MarkdownLayouts.part(block, color: color).content
            part.opacity = min(1, progress / fade)
        default:
            part.opacity = min(1, progress / (Double(units[index]) + fade))
        }
        return part
    }

    static func revealed(_ text: NSAttributedString, progress: Double) -> NSAttributedString {
        let string = text.string as NSString
        let length = string.length
        var cut = min(length, max(0, Int(progress.rounded(.up))))
        // Lay out the whole word being written, invisible where not yet
        // shown, so it doesn't jump to the next line as it grows.
        while cut < length, !isSpace(string.character(at: cut)) {
            cut += 1
        }
        if cut < length, cut > 0 {
            cut = NSMaxRange(string.rangeOfComposedCharacterSequence(at: cut - 1))
        }
        let shown = NSMutableAttributedString(attributedString: text.attributedSubstring(from: NSRange(location: 0, length: cut)))
        let firstFading = max(0, Int(progress - StreamReveal.fade))
        guard firstFading < cut else { return shown }
        // Colors resolved once per call, in the current appearance (the
        // stream redraws every frame); the fade in steps, applied per run.
        var resolved: [ObjectIdentifier: NSColor] = [:]
        func base(_ color: NSColor) -> NSColor {
            if let known = resolved[ObjectIdentifier(color)] { return known }
            var result = color
            NSApp?.effectiveAppearance.performAsCurrentDrawingAppearance {
                result = color.usingColorSpace(.sRGB) ?? color
            }
            resolved[ObjectIdentifier(color)] = result
            return result
        }
        var index = firstFading
        while index < cut {
            var range = NSRange()
            let color = shown.attribute(.foregroundColor, at: index, longestEffectiveRange: &range,
                                        in: NSRange(location: index, length: cut - index)) as? NSColor ?? .labelColor
            let solid = base(color)
            var position = index
            let runEnd = min(NSMaxRange(range), cut)
            while position < runEnd {
                let step = fadeStep(progress - Double(position))
                var stepEnd = position + 1
                while stepEnd < runEnd, fadeStep(progress - Double(stepEnd)) == step { stepEnd += 1 }
                if step < fadeSteps {
                    let alpha = CGFloat(step) / CGFloat(fadeSteps)
                    shown.addAttribute(
                        .foregroundColor, value: solid.withAlphaComponent(solid.alphaComponent * alpha),
                        range: NSRange(location: position, length: stepEnd - position))
                }
                position = stepEnd
            }
            index = runEnd
        }
        return shown
    }

    private static let fadeSteps = 16

    /// How far a character `ahead` units behind the frontier has faded in,
    /// in steps of 0...fadeSteps.
    private static func fadeStep(_ behind: Double) -> Int {
        Int((min(1, max(0, behind / StreamReveal.fade)) * Double(fadeSteps)).rounded(.down))
    }

    private static func isSpace(_ unit: unichar) -> Bool {
        unit == 0x20 || unit == 0x0A || unit == 0x09 || unit == 0x0D || unit == 0xA0 || unit == 0x2028
    }

    /// `code` up to the end of the line that contains `offset`.
    static func lines(_ code: String, upTo offset: Int) -> String {
        let utf16 = code.utf16
        guard offset < utf16.count else { return code }
        let start = utf16.index(utf16.startIndex, offsetBy: max(0, offset))
        guard let end = code[start...].firstIndex(of: "\n") else { return code }
        return String(code[..<end])
    }

    static func rowUnits(_ cells: [[MdSpan]]) -> Int {
        max(8, cells.reduce(0) { $0 + $1.reduce(0) { $0 + $1.text.utf16.count } })
    }

    static func units(of block: MdBlock, part: MarkdownPart) -> Int {
        switch (part.content, block.kind) {
        case (.text(let text), _): max(1, text.length)
        case (.code, .code(_, let code, _, _)): max(1, code.utf16.count)
        case (.table, .table(_, let header, let rows)): rows.reduce(rowUnits(header)) { $0 + rowUnits($1) }
        case (.rule, _): 4
        default: 12
        }
    }
}
