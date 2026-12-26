import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// The questions on a local model, pressed in a real window: the panel is a
/// popover that closes in the same moment, and a dialog can get lost then
/// (docs/features/local-models.md, "Warnings").
@MainActor
final class LocalModelDialogTests: XCTestCase {
    private var picked: [ModeChoice] = []
    private var left: [Bool] = []

    func testFullAccessAsksInADialogAndChangesNothingBefore() throws {
        let window = show(ModeState(mode: .auto, local: true))
        defer { close(window) }
        try click(window)
        // The last row.
        try click(XCTUnwrap(panel(of: window)), up: 40)
        let dialog = try XCTUnwrap(sheet(of: window), "the question didn't open")
        XCTAssertFalse(window.childWindows?.contains(where: \.isVisible) == true, "the panel stayed open")
        XCTAssertEqual(picked, [])
        try answer("Until I Turn It Off", in: dialog)
        XCTAssertEqual(picked, [.fullAccess(open: true)])
    }

    func testLeavingTheSandboxAsksAndCancelLeavesItAsItIs() throws {
        let window = show(ModeState(mode: .fullAccess, open: true, local: true, sandbox: SandboxChoice(outside: false)))
        defer { close(window) }
        for (button, expected) in [("Cancel", []), ("Leave the Sandbox", [true])] {
            try click(window)
            // The row over "No time limit".
            try click(XCTUnwrap(panel(of: window)), up: 72)
            let dialog = try XCTUnwrap(sheet(of: window), "the question didn't open")
            XCTAssertEqual(left, [])
            try answer(button, in: dialog)
            XCTAssertEqual(left, expected)
        }
        XCTAssertEqual(picked, [])
    }

    /// Another device switches the chat to an agent whose Full access leaves
    /// the sandbox: the question said it stays on.
    func testTheQuestionGoesWhenTheChatChanges() throws {
        for changed in [ModeState(mode: .auto), ModeState(mode: .ask, local: true)] {
            let window = show(ModeState(mode: .auto, local: true))
            defer { close(window) }
            try click(window)
            try click(XCTUnwrap(panel(of: window)), up: 40)
            XCTAssertNotNil(sheet(of: window))
            try XCTUnwrap(window.contentView as? NSHostingView<AnyView>).rootView = chip(changed)
            settle { window.attachedSheet == nil }
            XCTAssertNil(window.attachedSheet)
            XCTAssertEqual(picked, [])
        }
    }

    private func chip(_ state: ModeState) -> AnyView {
        AnyView(ModeChip(
            state: state, pick: { self.picked.append($0) }, end: {}, leaveSandbox: { self.left.append($0) }
        ).frame(width: 500, height: 500))
    }

    private func show(_ state: ModeState) -> NSWindow {
        (picked, left) = ([], [])
        let window = KeyWindow(
            contentRect: NSRect(x: 0, y: 0, width: 500, height: 500), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: chip(state))
        window.orderFront(nil)
        settle()
        return window
    }

    private func close(_ window: NSWindow) {
        window.attachedSheet.map(window.endSheet)
        window.close()
    }

    private func panel(of window: NSWindow) -> NSWindow? {
        settle { window.childWindows?.contains(where: \.isVisible) == true }
        return window.childWindows?.first(where: \.isVisible)
    }

    private func sheet(of window: NSWindow) -> NSWindow? {
        settle { window.attachedSheet != nil }
        return window.attachedSheet
    }

    /// Turns the run loop until it is so, or for a moment.
    private func settle(until done: (() -> Bool)? = nil) {
        let end = Date().addingTimeInterval(done == nil ? 0.5 : 10)
        let done = done ?? { false }
        while !done(), Date() < end { RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
    }

    /// A click, `up` points from the window's lower edge or in its middle.
    private func click(_ window: NSWindow, up: CGFloat? = nil) throws {
        let size = try XCTUnwrap(window.contentView).frame.size
        let at = NSPoint(x: size.width / 2, y: up ?? size.height / 2)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)))
        }
        settle()
    }

    private func answer(_ title: String, in dialog: NSWindow) throws {
        func buttons(_ view: NSView) -> [NSButton] {
            ((view as? NSButton).map { [$0] } ?? []) + view.subviews.flatMap(buttons)
        }
        let all = buttons(try XCTUnwrap(dialog.contentView))
        try XCTUnwrap(all.first { $0.title == title }, "no \(title) in \(all.map(\.title))").performClick(nil)
        settle()
    }
}

/// Takes clicks like the front window, without taking the focus from
/// whoever works on this Mac.
private final class KeyWindow: NSWindow {
    override var isKeyWindow: Bool { true }
}
