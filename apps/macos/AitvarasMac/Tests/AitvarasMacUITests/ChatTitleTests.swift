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

    private func view(_ title: String, canRename: Bool = true) -> AnyView {
        AnyView(ChatTitle(title: title, detail: "Garden", rename: canRename ? { [unowned self] in renamed.append($0) } : nil)
            .frame(width: 500, height: 40, alignment: .leading))
    }

    private func show(canRename: Bool = true) {
        window.contentView = NSHostingView(rootView: view("Garden plan", canRename: canRename))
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

    /// Through the app, as a real click: one given to the window alone
    /// passes no event monitor. The view is laid out while the button is held.
    private func click(x: CGFloat) throws {
        let real = ClickElsewhere.buttonIsDown
        defer { ClickElsewhere.buttonIsDown = real }
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            ClickElsewhere.buttonIsDown = { type == .leftMouseDown }
            NSApplication.shared.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: NSPoint(x: x, y: 20), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)))
            settle(for: 0.1)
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
        // Nothing there takes the focus.
        try click(x: 460)
        settle(until: { self.field == nil }, for: 3)
        XCTAssertNil(self.field)
        XCTAssertEqual(renamed, [])
        // The title is back, and can be clicked again.
        XCTAssertEqual(try startRenaming().string, "Garden plan")
    }

    func testReturnOnTheOldNameKeepsTheOneTheAgentGaveMeanwhile() throws {
        show()
        let field = try startRenaming()
        (window.contentView as? NSHostingView<AnyView>)?.rootView = view("Beds and paths")
        settle()
        XCTAssertEqual(field.string, "Garden plan")
        // Typed again, so the field has seen the new name by Return.
        field.insertText("Garden pla", replacementRange: NSRange(location: 0, length: 11))
        settle()
        field.insertText("n", replacementRange: field.selectedRange())
        settle()
        field.doCommand(by: #selector(NSResponder.insertNewline(_:)))
        settle(until: { self.field == nil }, for: 3)
        XCTAssertNil(self.field)
        XCTAssertEqual(renamed, [])
    }

    /// The sidebar's rows use the field by itself: Return on the name it
    /// opened with is no rename there either.
    func testAFieldInARowKeepsTheNameTheAgentGaveMeanwhile() throws {
        var cancelled = 0
        func row(_ name: String) -> AnyView {
            AnyView(InlineName("Title", text: name) { [unowned self] in renamed.append($0) } cancel: { cancelled += 1 }
                .frame(width: 500, height: 40))
        }
        let hosting = NSHostingView(rootView: row("New chat"))
        window.contentView = hosting
        window.orderBack(nil)
        settle(until: { self.field != nil }, for: 3)
        let field = try XCTUnwrap(field)
        hosting.rootView = row("Beds and paths")
        settle()
        XCTAssertEqual(field.string, "New chat")
        field.doCommand(by: #selector(NSResponder.insertNewline(_:)))
        settle()
        XCTAssertEqual(renamed, [])
        XCTAssertEqual(cancelled, 1)
    }

    func testAClickOnAButtonBesideTheFieldArrives() throws {
        var pressed = 0
        window.contentView = NSHostingView(rootView: HStack {
            ChatTitle(title: "Garden plan", detail: "", rename: { [unowned self] in renamed.append($0) })
            Button("Parent") { pressed += 1 }.buttonStyle(.plain)
            Spacer()
        }.frame(width: 500, height: 40, alignment: .leading))
        window.orderBack(nil)
        settle()
        _ = try startRenaming()
        settle()
        try click(x: 300)
        settle(until: { self.field == nil }, for: 3)
        XCTAssertEqual(pressed, 1)
        XCTAssertNil(field)
        XCTAssertEqual(renamed, [])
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
