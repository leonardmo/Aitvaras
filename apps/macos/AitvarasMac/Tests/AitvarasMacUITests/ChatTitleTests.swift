import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// shell-and-sidebar.md, "Chat header": a click on the title renames the chat.
@MainActor
final class ChatTitleTests: XCTestCase {
    private var window: NSWindow!
    private var renamed: [String] = []

    override func setUp() async throws {
        _ = NSApplication.shared
        window = KeyWindow(
            contentRect: NSRect(x: 0, y: 0, width: 500, height: 40), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
    }

    override func tearDown() async throws {
        window.contentView = nil
        window.close()
    }

    private func show(canRename: Bool = true) {
        let title = ChatTitle(
            title: "Garden plan", detail: "Garden", rename: canRename ? { [unowned self] in renamed.append($0) } : nil)
        window.contentView = NSHostingView(rootView: title.frame(width: 500, height: 40, alignment: .leading))
        window.orderBack(nil)
        settle()
    }

    private func settle(until done: () -> Bool = { false }, for time: TimeInterval = 0.3) {
        let end = Date().addingTimeInterval(time)
        while !done(), Date() < end {
            window.contentView?.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
    }

    private func click(x: CGFloat) throws {
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: NSPoint(x: x, y: 20), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)))
        }
    }

    private var field: NSTextView? { window.firstResponder as? NSTextView }

    private func startRenaming() throws -> NSTextView {
        try click(x: 30)
        settle(until: { self.field != nil }, for: 3)
        return try XCTUnwrap(field, "a click makes the title a field")
    }

    func testReturnRenames() throws {
        show()
        let field = try startRenaming()
        XCTAssertEqual(field.string, "Garden plan")
        XCTAssertEqual(field.selectedRange(), NSRange(location: 0, length: 11), "typing replaces the name")
        field.insertText("  Pond plan ", replacementRange: field.selectedRange())
        field.doCommand(by: #selector(NSResponder.insertNewline(_:)))
        settle(until: { self.field == nil }, for: 3)
        XCTAssertEqual(renamed, ["Pond plan"])
        XCTAssertNil(self.field)
    }

    func testEscapeAnEmptyNameTheSameNameAndAClickElsewhereChangeNothing() throws {
        show()
        for (typed, key) in [
            ("Pond", #selector(NSResponder.cancelOperation(_:))), ("   ", #selector(NSResponder.insertNewline(_:))),
            ("Garden plan", #selector(NSResponder.insertNewline(_:))),
        ] {
            let field = try startRenaming()
            field.insertText(typed, replacementRange: field.selectedRange())
            field.doCommand(by: key)
            settle(until: { self.field == nil }, for: 3)
            XCTAssertNil(self.field, "'\(typed)' closes the field")
            settle()
        }
        let field = try startRenaming()
        field.insertText("Pond", replacementRange: field.selectedRange())
        window.makeFirstResponder(nil)
        settle()
        XCTAssertNil(self.field)
        XCTAssertEqual(renamed, [])
        // The title is back, and can be clicked again.
        XCTAssertEqual(try startRenaming().string, "Garden plan")
    }

    /// The rest of the header still moves the window, and a copy's name stays.
    func testOnlyTheTitleOfAChatThatCanBeRenamedReacts() throws {
        show()
        try click(x: 300)
        settle()
        XCTAssertNil(field)
        show(canRename: false)
        try click(x: 30)
        settle()
        XCTAssertNil(field)
    }
}

/// Takes clicks like the front window, without taking the focus from
/// whoever works on this Mac.
private final class KeyWindow: NSWindow {
    override var isKeyWindow: Bool { true }
}
