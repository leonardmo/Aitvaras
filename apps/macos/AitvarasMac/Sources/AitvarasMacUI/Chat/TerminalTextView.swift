import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The terminal: shows a command's output and hands it the keys. Nothing
/// typed ever gets into the text; what the program echoes does.
final class TerminalTextView: NSTextView {
    var output: TerminalOutput?
    var send: (TerminalInput) -> Void = { _ in }
    /// Asks before a paste of several lines.
    var askPaste: (_ text: String, _ lines: Int) -> Void = { _, _ in }
    var takesKeys = false { didSet { if takesKeys != oldValue { needsDisplay = true } } }
    var pasteboard = NSPasteboard.general
    /// What an input method is composing. It isn't shown; the finished
    /// characters go to the command.
    private var composing = ""

    static func make() -> TerminalTextView {
        // Built from its parts, so nothing but the output holds the text.
        let output = TerminalOutput()
        let layout = NSLayoutManager()
        layout.allowsNonContiguousLayout = true
        output.text.addLayoutManager(layout)
        let container = NSTextContainer(size: NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        container.lineFragmentPadding = 0
        layout.addTextContainer(container)
        let view = TerminalTextView(frame: .zero, textContainer: container)
        view.output = output
        view.isRichText = false
        view.importsGraphics = false
        view.allowsUndo = false
        view.usesFindBar = false
        view.isAutomaticLinkDetectionEnabled = false
        view.isAutomaticDataDetectionEnabled = false
        view.isAutomaticQuoteSubstitutionEnabled = false
        view.isAutomaticDashSubstitutionEnabled = false
        view.isAutomaticTextReplacementEnabled = false
        view.isAutomaticSpellingCorrectionEnabled = false
        view.isContinuousSpellCheckingEnabled = false
        view.isGrammarCheckingEnabled = false
        view.drawsBackground = false
        view.textContainerInset = NSSize(width: AitvarasTokens.Space.md, height: AitvarasTokens.Space.sm)
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        return view
    }

    // MARK: Keys

    override func keyDown(with event: NSEvent) {
        guard takesKeys else { return super.keyDown(with: event) }
        if composing.isEmpty, let input = Self.input(for: event) { return give(input) }
        interpretKeyEvents([event])
    }

    private func give(_ input: TerminalInput) {
        (enclosingScrollView as? TerminalScrollView)?.followEnd()
        send(input)
    }

    /// A key that isn't text; `nil` for the input method to make text of.
    static func input(for event: NSEvent) -> TerminalInput? {
        let modifiers = event.modifierFlags
        if modifiers.contains(.command) { return nil }
        if event.keyCode == 53 { return .key(key: .escape) }
        let key: TerminalKey? = switch event.specialKey {
        case .carriageReturn, .enter, .newline: .enter
        case .tab: modifiers.contains(.shift) ? .backTab : .tab
        case .backTab: .backTab
        case .delete, .backspace: .backspace
        case .deleteForward: .delete
        case .upArrow: .up
        case .downArrow: .down
        case .leftArrow: .left
        case .rightArrow: .right
        case .home: .home
        case .end: .end
        case .pageUp: .pageUp
        case .pageDown: .pageDown
        default: nil
        }
        if let key { return .key(key: key) }
        if modifiers.contains(.control), let character = event.charactersIgnoringModifiers, character.count == 1 {
            return .control(character: character)
        }
        return nil
    }

    override func insertText(_ string: Any, replacementRange: NSRange) {
        composing = ""
        guard takesKeys, let text = Self.string(string), !text.isEmpty else { return }
        // Lines that an input method or another tool puts in at once are a paste. Only a line end of its own is Return.
        if text.count > 1, text.contains(where: \.isNewline) { put(text) } else { give(.text(text: text)) }
    }

    /// Key bindings that edit text mean nothing here.
    override func doCommand(by selector: Selector) {}

    override func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        composing = Self.string(string) ?? ""
    }

    override func unmarkText() { composing = "" }
    override func hasMarkedText() -> Bool { !composing.isEmpty }
    override func markedRange() -> NSRange {
        composing.isEmpty ? NSRange(location: NSNotFound, length: 0) : NSRange(location: 0, length: composing.utf16.count)
    }

    override func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        guard let window, let caret = caretRect() else { return .zero }
        return window.convertToScreen(convert(caret, to: nil))
    }

    private static func string(_ value: Any) -> String? {
        value as? String ?? (value as? NSAttributedString)?.string
    }

    /// Every other way to change the text: cut, delete, a service, a spelling
    /// fix. The output is the program's.
    override func shouldChangeText(in range: NSRange, replacementString: String?) -> Bool { false }
    override func shouldChangeText(inRanges ranges: [NSValue], replacementStrings: [String]?) -> Bool { false }
    override var acceptableDragTypes: [NSPasteboard.PasteboardType] { [] }

    // MARK: Copy and paste

    override func copy(_ sender: Any?) {
        guard let output else { return }
        let text = output.copy(selectedRanges.map(\.rangeValue).filter { $0.length > 0 })
        guard !text.isEmpty else { return }
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    override func paste(_ sender: Any?) {
        guard takesKeys, let text = pasteboard.string(forType: .string), !text.isEmpty else { return }
        put(text)
    }

    private func put(_ text: String) {
        guard let output else { return }
        if output.takesPaste { return give(.paste(text: text)) }
        // One line stays unsent until the user presses Return.
        let line = text.trimmingCharacters(in: .newlines)
        let lines = line.split(omittingEmptySubsequences: false) { $0.isNewline }.count
        if lines > 1 { askPaste(text, lines) } else { give(.paste(text: line)) }
    }

    override func pasteAsPlainText(_ sender: Any?) { paste(sender) }
    override func pasteAsRichText(_ sender: Any?) { paste(sender) }

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        switch item.action {
        case #selector(copy(_:)): selectedRange().length > 0
        case #selector(paste(_:)), #selector(pasteAsPlainText(_:)): takesKeys
        case #selector(selectAll(_:)): true
        default: false
        }
    }

    // MARK: The caret

    override var shouldDrawInsertionPoint: Bool { false }

    override func becomeFirstResponder() -> Bool {
        needsDisplay = true
        return super.becomeFirstResponder()
    }

    override func resignFirstResponder() -> Bool {
        needsDisplay = true
        composing = ""
        return super.resignFirstResponder()
    }

    /// The cell the cursor is in; `nil` when the program hides it.
    func caretRect() -> NSRect? {
        guard let output, let cursor = output.cursor, let layoutManager, cursor.line >= output.first,
              cursor.line - output.first < UInt64(output.lineCount) else { return nil }
        let cell = TerminalStyles.cell
        let start = output.start(of: Int(cursor.line - output.first))
        let string = output.text.string as NSString
        let end = string.range(of: "\n", range: NSRange(location: start, length: string.length - start)).location
        let line = string.substring(with: NSRange(location: start, length: (end == NSNotFound ? string.length : end) - start))
        var column = 0
        var index = start
        for character in line where column < Int(cursor.column) {
            column += TerminalStyles.columns(character)
            index += character.utf16.count
        }
        var origin = NSPoint.zero
        if index < string.length {
            // A character, or the line's end.
            let glyph = layoutManager.glyphIndexForCharacter(at: index)
            origin = layoutManager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil).origin
            origin.x += layoutManager.location(forGlyphAt: glyph).x
        } else if string.length > 0, let textContainer {
            let last = NSRange(location: layoutManager.glyphIndexForCharacter(at: string.length - 1), length: 1)
            origin = layoutManager.lineFragmentRect(forGlyphAt: last.location, effectiveRange: nil).origin
            if start == string.length {
                origin.y += cell.height
            } else {
                origin.x = layoutManager.boundingRect(forGlyphRange: last, in: textContainer).maxX
            }
        }
        origin.x += CGFloat(max(0, Int(cursor.column) - column)) * cell.width
        return NSRect(origin: origin, size: cell)
            .offsetBy(dx: textContainerOrigin.x, dy: textContainerOrigin.y)
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard takesKeys, let caret = caretRect(), caret.intersects(dirtyRect) else { return }
        let color = NSColor(AitvarasTokens.Color.Text.terminalCommand)
        if window?.firstResponder === self, window?.isKeyWindow == true {
            color.withAlphaComponent(0.6).setFill()
            caret.fill(using: .sourceOver)
        } else {
            color.setStroke()
            NSBezierPath(rect: caret.insetBy(dx: 0.5, dy: 0.5)).stroke()
        }
    }
}

/// Follows the end of the output until the user scrolls back, and tells
/// the command how many characters fit.
final class TerminalScrollView: NSScrollView {
    let textView = TerminalTextView.make()
    var resized: (_ columns: UInt16, _ rows: UInt16) -> Void = { _, _ in }
    private(set) var follows = true
    private var fits: (UInt16, UInt16)?
    /// The view itself is moving the text, not the user.
    private var moving = false

    init() {
        super.init(frame: .zero)
        drawsBackground = false
        borderType = .noBorder
        hasVerticalScroller = true
        scrollerStyle = .overlay
        documentView = textView
        contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(
            self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification, object: contentView)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func show(_ output: TerminalOutput) {
        guard textView.output !== output else { return }
        textView.output?.change = { $0() }
        textView.output = output
        textView.layoutManager?.replaceTextStorage(output.text)
        output.change = { [weak self] apply in
            guard let self else { return apply() }
            moving = true
            apply()
            moving = false
            textView.needsDisplay = true
            if follows { followEnd() }
        }
        followEnd()
    }

    func followEnd() {
        follows = true
        moving = true
        textView.scrollRangeToVisible(NSRange(location: textView.textStorage?.length ?? 0, length: 0))
        let bottom = max(0, textView.frame.height - contentView.bounds.height)
        contentView.scroll(to: NSPoint(x: 0, y: bottom))
        reflectScrolledClipView(contentView)
        moving = false
    }

    @objc private func scrolled() {
        guard !moving else { return }
        follows = contentView.bounds.maxY >= textView.frame.height - TerminalStyles.cell.height / 2
    }

    override func layout() {
        moving = true
        super.layout()
        moving = false
        let cell = TerminalStyles.cell
        let inset = textView.textContainerInset
        let columns = UInt16(clamping: Int((contentSize.width - 2 * inset.width) / cell.width))
        let rows = UInt16(clamping: Int((contentSize.height - 2 * inset.height) / cell.height))
        if columns > 0, rows > 0, fits.map({ $0 != (columns, rows) }) ?? true {
            fits = (columns, rows)
            resized(columns, rows)
        }
        if follows { followEnd() }
    }

    /// ⌃⌘T: from the message field to the terminal and back.
    static func switchFocus(in window: NSWindow) {
        func find<View: NSView>(_ type: View.Type, in view: NSView?) -> View? {
            guard let view, !view.isHiddenOrHasHiddenAncestor else { return nil }
            if let found = view as? View { return found }
            for child in view.subviews { if let found = find(type, in: child) { return found } }
            return nil
        }
        let target: NSView? = window.firstResponder is TerminalTextView
            ? find(PastingTextView.self, in: window.contentView) : find(TerminalTextView.self, in: window.contentView)
        if let target { window.makeFirstResponder(target) }
    }
}

struct TerminalView: NSViewRepresentable {
    let output: TerminalOutput
    let label: String
    let takesKeys: Bool
    /// Whether to take the keyboard now; it says so once.
    var takesFocus: () -> Bool = { false }
    var send: (TerminalInput) -> Void = { _ in }
    var resized: (_ columns: UInt16, _ rows: UInt16) -> Void = { _, _ in }
    var askPaste: (_ text: String, _ lines: Int) -> Void = { _, _ in }

    func makeNSView(context: Context) -> TerminalScrollView { TerminalScrollView() }

    func updateNSView(_ view: TerminalScrollView, context: Context) {
        view.resized = resized
        view.textView.send = send
        view.textView.askPaste = askPaste
        view.textView.takesKeys = takesKeys
        view.textView.setAccessibilityLabel(label)
        view.show(output)
        if takesFocus() {
            DispatchQueue.main.async { view.window?.makeFirstResponder(view.textView) }
        }
    }
}
