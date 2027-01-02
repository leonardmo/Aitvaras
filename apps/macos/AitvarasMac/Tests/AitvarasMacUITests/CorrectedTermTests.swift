import AitvarasCore
import AppKit
@testable import AitvarasMacUI
import SwiftUI
import XCTest

/// Dictated words that were written as terms of their chat (composer.md,
/// "Dictation"), and the lists of the user's own words.
@MainActor
final class CorrectedTermTests: XCTestCase {
    private let change = DictatedTerm(start: 4, length: 6, heard: "Uni FFI")

    private func marked(_ draft: Draft) -> [String] {
        draft.corrected.map { (draft.text as NSString).substring(with: $0.range) }
    }

    func testAMarkMovesWithItsWordAndGoesWithAnEdit() {
        let draft = Draft(.chat(id: "c"))
        // An emoji is two units.
        draft.text = "👍 Well"
        draft.insert("the UniFFI part", changes: [change])
        XCTAssertEqual(draft.text, "👍 Well the UniFFI part")
        XCTAssertEqual(marked(draft), ["UniFFI"])
        draft.text = "So 👍 Well the UniFFI part"
        draft.text += ", then"
        XCTAssertEqual(marked(draft), ["UniFFI"])
        // A second one in front, over a selection.
        draft.selected = NSRange(location: 0, length: 2)
        draft.insert("the UniFFI one", changes: [change])
        XCTAssertEqual(draft.text, "the UniFFI one 👍 Well the UniFFI part, then")
        XCTAssertEqual(marked(draft), ["UniFFI", "UniFFI"])
        XCTAssertEqual(Set(draft.corrected.map(\.range.location)), [4, 27])
        // Edited inside, then made longer.
        draft.text = "the UnFFI one 👍 Well the UniFFI part, then"
        XCTAssertEqual(draft.corrected.map(\.range.location), [26])
        draft.text = "the UnFFI one 👍 Well the UniFFIs part, then"
        XCTAssertEqual(draft.corrected, [])
    }

    func testTheSameWordsInFrontDontMoveTheMarkTwice() {
        let draft = Draft(.chat(id: "c"))
        draft.insert("UniFFI", changes: [DictatedTerm(start: 0, length: 6, heard: "Uni FFI")])
        draft.selected = NSRange(location: 0, length: 0)
        draft.insert("UniFFI", changes: [DictatedTerm(start: 0, length: 6, heard: "Uni FFI")])
        XCTAssertEqual(draft.text, "UniFFI UniFFI")
        XCTAssertEqual(Set(draft.corrected.map(\.range.location)), [0, 7])
    }

    func testAnEmptiedMessageHasNone() {
        let draft = Draft(.chat(id: "c"))
        draft.insert("the UniFFI part", changes: [change])
        draft.text = ""
        XCTAssertEqual(draft.corrected, [])
    }

    /// The field itself: underline, Undo, and ⌘Z after it.
    func testTheFieldUnderlinesAndUndoes() throws {
        _ = NSApplication.shared
        let draft = Draft(.chat(id: "c"))
        draft.insert("the UniFFI part", changes: [change])
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 400, height: 100), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let host = NSHostingView(rootView: Field(draft: draft))
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        let view = try XCTUnwrap(find(in: host))
        XCTAssertEqual(underlined(view), ["UniFFI"])

        let actions = try XCTUnwrap(view.accessibilityCustomActions())
        XCTAssertEqual(actions.map(\.name), ["Undo UniFFI, heard Uni FFI"])
        XCTAssertEqual(actions.first?.handler?(), true)
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(draft.text, "the Uni FFI part")
        XCTAssertEqual(draft.corrected, [])
        XCTAssertEqual(underlined(view), [])

        view.undoManager?.undo()
        XCTAssertEqual(draft.text, "the UniFFI part")
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(underlined(view), [], "the user's own text now, and a click does nothing")
        view.undoManager?.redo()
        XCTAssertEqual(draft.text, "the Uni FFI part", "what the field shows is what Send takes")
    }

    /// The mouse, from the button going down on the word to Undo.
    func testAClickOnTheWordShowsWhatWasHeardAndUndoes() async throws {
        _ = NSApplication.shared
        let draft = Draft(.chat(id: "c"))
        draft.insert("the UniFFI part", changes: [change])
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 400, height: 100), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let host = NSHostingView(rootView: Field(draft: draft))
        window.contentView = host
        window.orderFrontRegardless()
        host.layoutSubtreeIfNeeded()
        let view = try XCTUnwrap(find(in: host))
        func middle(of range: NSRange) -> NSPoint {
            let word = window.convertFromScreen(view.firstRect(forCharacterRange: range, actualRange: nil))
            return NSPoint(x: word.midX, y: word.midY)
        }

        click(at: middle(of: NSRange(location: 0, length: 3)), in: window, on: view)
        XCTAssertLessThan(view.selectedRange().location, 4, "the click arrived")
        XCTAssertNil(window.childWindows?.first, "an ordinary word says nothing")
        click(at: middle(of: NSRange(location: 4, length: 6)), in: window, on: view)
        let shown = try XCTUnwrap(window.childWindows?.first)
        let content = try XCTUnwrap(shown.contentView)
        content.layoutSubtreeIfNeeded()
        // Undo is at the right, before the padding.
        let inside = content.convert(content.bounds, to: nil)
        for _ in 0..<100 where draft.text == "the UniFFI part" {
            click(at: NSPoint(x: inside.maxX - 40, y: inside.midY), in: shown)
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertEqual(draft.text, "the Uni FFI part")
        XCTAssertEqual(draft.corrected, [])
    }

    /// `view` gets it directly: a window of an app that isn't active keeps the
    /// first click for itself.
    private func click(at point: NSPoint, in window: NSWindow, on view: NSView? = nil) {
        func event(_ type: NSEvent.EventType) -> NSEvent {
            NSEvent.mouseEvent(
                with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        }
        // A text field waits for the button to come up before it returns.
        NSApp.postEvent(event(.leftMouseUp), atStart: false)
        let down = event(.leftMouseDown)
        if let view { view.mouseDown(with: down) } else { window.sendEvent(down) }
        if let up = NSApp.nextEvent(matching: .leftMouseUp, until: .now, inMode: .default, dequeue: true) { window.sendEvent(up) }
    }

    private struct Field: View {
        @Bindable var draft: Draft
        var body: some View {
            ComposerEditor(
                text: $draft.text, focusRequest: 0, submit: {}, pasteFiles: { _ in false }, pastePicture: { _ in false },
                corrected: draft.corrected)
        }
    }

    private func find(in view: NSView) -> PastingTextView? {
        view as? PastingTextView ?? view.subviews.lazy.compactMap { self.find(in: $0) }.first
    }

    private func underlined(_ view: NSTextView) -> [String] {
        var found: [String] = []
        let text = view.textStorage!
        text.enumerateAttribute(.underlineStyle, in: NSRange(location: 0, length: text.length)) { style, range, _ in
            if style != nil { found.append((text.string as NSString).substring(with: range)) }
        }
        return found
    }

    func testWhatMayBeAddedToAList() {
        func problem(_ typed: String, _ words: [String] = ["Redis"], most: Int = 3) -> String? {
            WordList.problem(typed, in: words, most: most, maxLength: 10)
        }
        XCTAssertNil(problem("  Uni   FFI "))
        XCTAssertEqual(WordList.trimmed("  Uni   FFI "), "Uni FFI")
        XCTAssertEqual(problem(" Redis "), "This word is there already.")
        XCTAssertEqual(problem("Kafka", most: 1), "At most 1 words.")
        XCTAssertEqual(problem("a"), "At least 2 characters.")
        XCTAssertEqual(problem("abcdefghijk"), "At most 10 characters.")
        XCTAssertEqual(problem("--"), "A word needs a letter or a number.")
    }
}
