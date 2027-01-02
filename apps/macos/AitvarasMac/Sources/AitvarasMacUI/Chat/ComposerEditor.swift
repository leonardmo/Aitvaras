import AitvarasTokens
import AppKit
import SwiftUI

/// The composer's text field. An `NSTextView` rather than `TextEditor`,
/// which drops pasted pictures and files: those become attachments.
struct ComposerEditor: NSViewRepresentable {
    @Binding var text: String
    /// Raised to put the caret in the field.
    var focusRequest: Int
    /// The field comes back after a dictation: it then leaves the caret to
    /// another field that has it, such as a password in the terminal.
    var comesBack = false
    var submit: () -> Void
    /// Pasted files; false when they can't be attached here.
    var pasteFiles: ([URL]) -> Bool
    /// A pasted picture, as PNG.
    var pastePicture: (Data) -> Bool
    /// What is selected, whenever that changes.
    var selected: (NSRange) -> Void = { _ in }
    /// Where the cursor goes after the text was changed from outside; `nil`
    /// is the end.
    var takeCaret: () -> Int? = { nil }
    /// Dictated words that were written as terms, underlined.
    var corrected: [CorrectedTerm] = []
    /// The chat text size.
    var fontSize: CGFloat = Appearance.shared.chatSize

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = false
        scroll.hasHorizontalScroller = false
        scroll.borderType = .noBorder
        let view = PastingTextView()
        view.coordinator = context.coordinator
        view.delegate = context.coordinator
        view.isRichText = false
        view.importsGraphics = false
        view.allowsUndo = true
        view.drawsBackground = false
        view.font = .systemFont(ofSize: fontSize)
        view.textColor = .labelColor
        view.textContainerInset = .zero
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true
        view.isAutomaticQuoteSubstitutionEnabled = false
        view.isAutomaticDashSubstitutionEnabled = false
        view.setAccessibilityLabel("Message")
        // Files dropped on it are attachments, which the chat takes.
        view.unregisterDraggedTypes()
        view.registerForDraggedTypes([.string])
        view.string = text
        putCaret(in: view)
        context.coordinator.underline(in: view)
        scroll.documentView = view
        context.coordinator.followsUndo(in: view)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let view = scroll.documentView as? NSTextView else { return }
        if view.font?.pointSize != fontSize {
            view.font = .systemFont(ofSize: fontSize)
        }
        if view.string != text {
            view.string = text
            putCaret(in: view)
        }
        context.coordinator.underline(in: view)
        if context.coordinator.focusRequest != focusRequest {
            let yields = comesBack && context.coordinator.focusRequest == -1
            context.coordinator.focusRequest = focusRequest
            DispatchQueue.main.async {
                if yields, view.window?.firstResponder is NSTextView { return }
                view.window?.makeFirstResponder(view)
            }
        }
    }

    private func putCaret(in view: NSTextView) {
        let end = (text as NSString).length
        view.setSelectedRange(NSRange(location: min(takeCaret() ?? end, end), length: 0))
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: ComposerEditor
        var focusRequest = -1

        private var underlined: [CorrectedTerm] = []
        /// ⌘Z put back a word with the underline it had then.
        private var restored = false
        private weak var field: NSTextView?

        /// The field's own, not the window's: Undo stays within this text.
        private let undo = UndoManager()

        init(_ parent: ComposerEditor) { self.parent = parent }

        func undoManager(for view: NSTextView) -> UndoManager? { undo }

        func textDidChange(_ notification: Notification) {
            guard let view = notification.object as? NSTextView else { return }
            parent.text = view.string
        }

        /// ⌘Z and ⇧⌘Z change the field without `textDidChange`.
        func followsUndo(in view: NSTextView) {
            field = view
            for name in [Notification.Name.NSUndoManagerDidUndoChange, .NSUndoManagerDidRedoChange] {
                NotificationCenter.default.addObserver(self, selector: #selector(undone), name: name, object: undo)
            }
        }

        @objc private func undone() {
            guard let field, parent.text != field.string else { return }
            restored = true
            parent.text = field.string
        }

        func underline(in view: NSTextView) {
            // While a letter is being composed the field has marks of its own.
            guard let storage = view.textStorage, !view.hasMarkedText() else { return }
            let all = parent.corrected.filter { NSMaxRange($0.range) <= storage.length }
            guard restored || all != underlined || !all.isEmpty else { return }
            restored = false
            underlined = all
            storage.beginEditing()
            let whole = NSRange(location: 0, length: storage.length)
            storage.removeAttribute(.underlineStyle, range: whole)
            storage.removeAttribute(.underlineColor, range: whole)
            for term in all {
                storage.addAttributes([
                    .underlineStyle: NSUnderlineStyle.single.rawValue | NSUnderlineStyle.patternDot.rawValue,
                    .underlineColor: NSColor.secondaryLabelColor,
                ], range: term.range)
            }
            storage.endEditing()
            plainTyping(in: view)
        }

        /// What is typed beside an underlined word isn't underlined.
        private func plainTyping(in view: NSTextView) {
            view.typingAttributes[.underlineStyle] = nil
            view.typingAttributes[.underlineColor] = nil
        }

        func term(at index: Int) -> CorrectedTerm? {
            underlined.first { NSLocationInRange(index, $0.range) }
        }

        /// What was heard, with Undo.
        func show(_ term: CorrectedTerm, at rect: NSRect, in view: NSTextView) {
            let popover = NSPopover()
            popover.behavior = .transient
            popover.contentViewController = NSHostingController(
                rootView: HeardPopover(heard: term.heard) { [weak self, weak view, weak popover] in
                    popover?.close()
                    if let view { self?.putBack(term, in: view) }
                })
            popover.show(relativeTo: rect, of: view, preferredEdge: .minY)
        }

        /// As if the user had typed it, so ⌘Z brings the term back.
        func putBack(_ term: CorrectedTerm, in view: NSTextView) {
            // It may have moved or changed since.
            guard let now = underlined.first(where: { $0.id == term.id }) else { return }
            plainTyping(in: view)
            view.insertText(now.heard, replacementRange: now.range)
        }

        /// A screen reader can't click a word.
        func actions(in view: NSTextView) -> [NSAccessibilityCustomAction] {
            underlined.map { term in
                let word = (view.string as NSString).substring(with: term.range)
                return NSAccessibilityCustomAction(name: "Undo \(word), heard \(term.heard)") { [weak self, weak view] in
                    guard let self, let view else { return false }
                    putBack(term, in: view)
                    return true
                }
            }
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? NSTextView else { return }
            parent.selected(view.selectedRange())
            if !underlined.isEmpty { plainTyping(in: view) }
        }

        func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            guard selector == #selector(NSResponder.insertNewline(_:)) else { return false }
            // Shift-Return is a new line; Return sends.
            if NSApp.currentEvent?.modifierFlags.contains(.shift) == true {
                textView.insertNewlineIgnoringFieldEditor(nil)
            } else {
                parent.submit()
            }
            return true
        }

        /// Pictures and files on the pasteboard, if it holds them; text
        /// pastes as text.
        func paste(from board: NSPasteboard) -> Bool {
            let urls = board.readObjects(
                forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
            if !urls.isEmpty { return parent.pasteFiles(urls) }
            guard board.string(forType: .string) == nil else { return false }
            if let png = board.data(forType: .png) { return parent.pastePicture(png) }
            if let tiff = board.data(forType: .tiff),
               let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
                return parent.pastePicture(png)
            }
            return false
        }
    }
}

/// What the engine heard before the word became a term of the chat.
struct HeardPopover: View {
    let heard: String
    let undo: () -> Void

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.md) {
            Text("Heard: \(heard)")
                .font(.system(size: AitvarasTokens.Text.body))
                .foregroundStyle(AitvarasTokens.Color.Text.primary)
            Button("Undo", action: undo)
                .buttonStyle(.aitvaras(.secondary, size: .sm))
        }
        .padding(AitvarasTokens.Space.md)
    }
}

final class PastingTextView: NSTextView {
    weak var coordinator: ComposerEditor.Coordinator?

    override func mouseDown(with event: NSEvent) {
        // Comes back once the button is up.
        super.mouseDown(with: event)
        guard event.clickCount == 1, selectedRange().length == 0 else { return }
        showTerm(at: convert(event.locationInWindow, from: nil))
    }

    /// The underlined word at a point of this view, if one is there.
    func showTerm(at point: NSPoint) {
        let index = characterIndexForInsertion(at: point)
        // The cursor goes to the nearer side of a letter.
        for index in [index, index - 1] {
            guard let coordinator, let term = coordinator.term(at: index), let window else { continue }
            let onScreen = firstRect(forCharacterRange: term.range, actualRange: nil)
            let rect = convert(window.convertFromScreen(onScreen), from: nil)
            guard rect.contains(point) else { continue }
            return coordinator.show(term, at: rect, in: self)
        }
    }

    override func accessibilityCustomActions() -> [NSAccessibilityCustomAction]? {
        (super.accessibilityCustomActions() ?? []) + (coordinator?.actions(in: self) ?? [])
    }

    override func paste(_ sender: Any?) {
        if coordinator?.paste(from: .general) == true { return }
        super.paste(sender)
    }

    override func pasteAsPlainText(_ sender: Any?) {
        if coordinator?.paste(from: .general) == true { return }
        super.pasteAsPlainText(sender)
    }

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(paste(_:)) {
            let board = NSPasteboard.general
            if board.canReadObject(forClasses: [NSURL.self, NSImage.self], options: nil) { return true }
        }
        return super.validateUserInterfaceItem(item)
    }
}
