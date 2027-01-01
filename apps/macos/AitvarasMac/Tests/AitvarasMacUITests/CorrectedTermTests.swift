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
        view.undoManager?.redo()
        XCTAssertEqual(draft.text, "the Uni FFI part", "what the field shows is what Send takes")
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
