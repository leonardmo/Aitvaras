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
    /// ⌥Return: "Send after this turn". Nil when there is no such choice, and
    /// it is a new line then.
    var submitAfterTurn: (() -> Void)?
    /// Pasted files; false when they can't be attached here.
    var pasteFiles: ([URL]) -> Bool
    /// A pasted picture, as PNG.
    var pastePicture: (Data) -> Bool
    /// What is selected, whenever that changes.
    var selected: (NSRange) -> Void = { _ in }
    /// Where the cursor goes after the text was changed from outside; `nil`
    /// is the end.
    var takeCaret: () -> Int? = { nil }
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
        scroll.documentView = view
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

        /// The field's own, not the window's: Undo stays within this text.
        private let undo = UndoManager()

        init(_ parent: ComposerEditor) { self.parent = parent }

        func undoManager(for view: NSTextView) -> UndoManager? { undo }

        func textDidChange(_ notification: Notification) {
            guard let view = notification.object as? NSTextView else { return }
            parent.text = view.string
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? NSTextView else { return }
            parent.selected(view.selectedRange())
        }

        func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            // ⌥Return, as the system's key bindings name it.
            if selector == #selector(NSResponder.insertNewlineIgnoringFieldEditor(_:)),
               let submitAfterTurn = parent.submitAfterTurn {
                submitAfterTurn()
                return true
            }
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

final class PastingTextView: NSTextView {
    weak var coordinator: ComposerEditor.Coordinator?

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
