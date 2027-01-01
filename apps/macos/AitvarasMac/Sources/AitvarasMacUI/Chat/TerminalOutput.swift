import AitvarasCore
import AitvarasTokens
import AppKit
import Observation
import SwiftUI

extension NSAttributedString.Key {
    /// A line end that is only there because the terminal was too narrow: a
    /// copy leaves it out.
    static let terminalWrap = NSAttributedString.Key("AitvarasTerminalWrap")
}

/// One command's output as text, kept in step with the core's patches.
@MainActor
@Observable
final class TerminalOutput {
    @ObservationIgnored let text = NSTextStorage()
    /// The program takes a paste as one piece, so it needs no question.
    private(set) var takesPaste = false
    /// Sent to the chat, with nothing new since.
    private(set) var sent = false
    /// Counts the changes to the lines.
    @ObservationIgnored private var changes = 0
    @ObservationIgnored private(set) var cursor: TerminalCursor?
    /// The number of the first line in `text`.
    @ObservationIgnored private(set) var first: UInt64 = 0
    /// The length of each line, with the line end before it.
    @ObservationIgnored private var lengths: [Int] = []
    @ObservationIgnored private var wraps: [Bool] = []
    /// Called around every change, for the view that shows it.
    @ObservationIgnored var change: (_ apply: () -> Void) -> Void = { $0() }
    @ObservationIgnored var subscription: ScreenSubscription?

    var lineCount: Int { lengths.count }

    /// To call once what is here now was sent. Lines that came meanwhile
    /// weren't.
    func sending() -> @MainActor @Sendable () -> Void {
        let before = changes
        return { [weak self] in
            guard let self, changes == before else { return }
            sent = true
        }
    }

    /// No patch arrives once this returns.
    func close() async {
        await subscription?.close()
        subscription = nil
    }

    func apply(_ patches: [TerminalPatch]) {
        change {
            text.beginEditing()
            for patch in patches { apply(patch) }
            text.endEditing()
        }
    }

    private func apply(_ patch: TerminalPatch) {
        switch patch {
        case .reset(let first, let lines, let cursor, let takesPaste):
            self.first = first
            replace(from: 0, with: lines)
            // Much output at once arrives like this, too.
            changes += 1
            if sent { sent = false }
            self.cursor = cursor
            if self.takesPaste != takesPaste { self.takesPaste = takesPaste }
        case .lines(let from, let lines):
            guard from >= first, from - first <= UInt64(lengths.count) else { return }
            replace(from: Int(from - first), with: lines)
            changes += 1
            if sent { sent = false }
        case .trim(let first):
            guard first > self.first else { return }
            let count = min(lengths.count, Int(first - self.first))
            var gone = lengths[..<count].reduce(0, +)
            lengths.removeFirst(count)
            wraps.removeFirst(count)
            if !lengths.isEmpty {
                // Its line end belonged to the line before it.
                lengths[0] -= 1
                gone += 1
            }
            text.deleteCharacters(in: NSRange(location: 0, length: gone))
            self.first = first
        case .cursor(let cursor):
            self.cursor = cursor
        case .takesPaste(let takesPaste):
            self.takesPaste = takesPaste
        }
    }

    /// Where line `index` starts, after its line end.
    func start(of index: Int) -> Int {
        // From the end, where the changes are.
        let start = text.length - lengths[index...].reduce(0, +)
        return index == 0 ? start : start + 1
    }

    private func replace(from index: Int, with lines: [TerminalLine]) {
        let kept = text.length - lengths[index...].reduce(0, +)
        lengths.removeSubrange(index...)
        wraps.removeSubrange(index...)
        let new = NSMutableAttributedString()
        for line in lines {
            let before = new.length
            if !lengths.isEmpty {
                var attributes = TerminalStyles.plain
                if wraps.last == true { attributes[.terminalWrap] = true }
                new.append(NSAttributedString(string: "\n", attributes: attributes))
            }
            for span in line.spans {
                new.append(NSAttributedString(string: span.text, attributes: TerminalStyles.attributes(span.style)))
            }
            lengths.append(new.length - before)
            wraps.append(line.wrapped)
        }
        text.replaceCharacters(in: NSRange(location: kept, length: text.length - kept), with: new)
    }

    /// `ranges` as one text, without the line ends of a narrow terminal.
    func copy(_ ranges: [NSRange]) -> String {
        ranges.map { range in
            var result = ""
            text.enumerateAttribute(.terminalWrap, in: range) { wrap, part, _ in
                if wrap == nil { result += (text.string as NSString).substring(with: part) }
            }
            return result
        }.joined(separator: "\n")
    }
}

/// How the terminal's colors and styles look on `surface.terminal`.
@MainActor
enum TerminalStyles {
    static let font = NSFont.monospacedSystemFont(ofSize: AitvarasTokens.Text.footnote, weight: .regular)
    static let bold = NSFont.monospacedSystemFont(ofSize: AitvarasTokens.Text.footnote, weight: .bold)
    static let cell = NSSize(
        width: ("0" as NSString).size(withAttributes: [.font: font]).width,
        height: ceil(font.ascender - font.descender + font.leading) + AitvarasTokens.Space.xxs)

    static let paragraph: NSParagraphStyle = {
        let style = NSMutableParagraphStyle()
        // The core sends rows; one from before the panel got narrower
        // breaks here instead of being cut.
        style.lineBreakMode = .byCharWrapping
        style.minimumLineHeight = cell.height
        style.maximumLineHeight = cell.height
        return style
    }()

    static let plain: [NSAttributedString.Key: Any] = [
        .font: font, .paragraphStyle: paragraph, .foregroundColor: NSColor(AitvarasTokens.Color.Text.terminal),
    ]

    private static let named: [NSColor] = {
        typealias Tokens = AitvarasTokens.Color.Terminal
        return [
            Tokens.black, Tokens.red, Tokens.green, Tokens.yellow, Tokens.blue, Tokens.magenta, Tokens.cyan,
            Tokens.white, Tokens.brightBlack, Tokens.brightRed, Tokens.brightGreen, Tokens.brightYellow,
            Tokens.brightBlue, Tokens.brightMagenta, Tokens.brightCyan, Tokens.brightWhite,
        ].map { fixed(NSColor($0)) }
    }()
    /// The ground in light mode, the harder one to read light text on.
    private static let ground = fixed(NSColor(AitvarasTokens.Color.Surface.terminal))
    private static let light = fixed(NSColor(AitvarasTokens.Palette.Neutral.paper))
    private static let ink = fixed(NSColor(AitvarasTokens.Palette.Neutral.ink))

    private static func fixed(_ color: NSColor) -> NSColor {
        var result = color
        NSAppearance(named: .aqua)?.performAsCurrentDrawingAppearance {
            result = color.usingColorSpace(.sRGB) ?? color
        }
        return result
    }

    static func color(_ color: TerminalColor) -> NSColor {
        switch color {
        case .named(let index): named[Int(index) % named.count]
        case .rgb(let red, let green, let blue):
            NSColor(srgbRed: CGFloat(red) / 255, green: CGFloat(green) / 255, blue: CGFloat(blue) / 255, alpha: 1)
        }
    }

    static func attributes(_ style: TerminalStyle) -> [NSAttributedString.Key: Any] {
        var attributes = plain
        if style.bold { attributes[.font] = bold }
        if style.italic { attributes[.obliqueness] = 0.15 }
        if style.underline { attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
        var text = style.color.map(color)
        var back = style.background.map(color)
        if style.inverse { (text, back) = (back ?? ground, text ?? fixed(NSColor(AitvarasTokens.Color.Text.terminal))) }
        if let back { attributes[.backgroundColor] = back }
        if text != nil || back != nil {
            attributes[.foregroundColor] = readable(text ?? light, on: back ?? ground)
        }
        if style.dim, let shown = attributes[.foregroundColor] as? NSColor {
            attributes[.foregroundColor] = shown.withAlphaComponent(AitvarasTokens.Color.terminalDim.light)
        }
        return attributes
    }

    /// `color`, or black or white where it could hardly be read: output
    /// can't hide text in the color of its ground.
    static func readable(_ color: NSColor, on back: NSColor) -> NSColor {
        if contrast(color, back) >= 3 { return color }
        return contrast(light, back) >= contrast(ink, back) ? light : ink
    }

    static func contrast(_ a: NSColor, _ b: NSColor) -> CGFloat {
        let (x, y) = (luminance(a), luminance(b))
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }

    private static func luminance(_ color: NSColor) -> CGFloat {
        func linear(_ part: CGFloat) -> CGFloat {
            part <= 0.04045 ? part / 12.92 : pow((part + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }

    /// How many columns a character takes in a terminal.
    static func columns(_ character: Character) -> Int {
        guard let first = character.unicodeScalars.first else { return 0 }
        if character.unicodeScalars.contains(where: { $0.value == 0xFE0F }) { return 2 }
        return switch first.value {
        case 0x1100...0x115F, 0x2E80...0x303E, 0x3041...0xA4CF, 0xAC00...0xD7A3, 0xF900...0xFAFF, 0xFE30...0xFE6F,
             0xFF00...0xFF60, 0xFFE0...0xFFE6, 0x1F300...0x1F64F, 0x1F680...0x1F6FF, 0x1F900...0x1F9FF,
             0x20000...0x3FFFD: 2
        default: 1
        }
    }
}
