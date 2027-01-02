import AitvarasCore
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
            try click(XCTUnwrap(panel(of: window)), up: 60)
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

    /// local-models.md, "Restricted chats": only the user lifts the mark,
    /// after the warning, and never during a turn.
    func testLiftingARestrictionAsksFirst() throws {
        var lifted = 0
        func badge(_ canLift: Bool) -> AnyView {
            AnyView(RestrictedBadge(canLift: canLift) { lifted += 1 }.frame(width: 500, height: 500))
        }
        let window = show(badge(true))
        defer { close(window) }
        for (button, expected) in [("Cancel", 0), ("Allow Cloud Models", 1)] {
            try click(window)
            let dialog = try XCTUnwrap(sheet(of: window), "the question didn't open")
            XCTAssertEqual(lifted, 0)
            try answer(button, in: dialog)
            XCTAssertEqual(lifted, expected)
        }
        // A turn starts while the question is open.
        try click(window)
        XCTAssertNotNil(sheet(of: window))
        try XCTUnwrap(window.contentView as? NSHostingView<AnyView>).rootView = badge(false)
        settle { window.attachedSheet == nil }
        XCTAssertNil(window.attachedSheet)
        try click(window)
        XCTAssertNil(window.attachedSheet)
        XCTAssertEqual(lifted, 1)
    }

    /// Wherever the user clicks in the picker of a restricted chat, only
    /// local models are picked, also when the chat's own agent is a cloud one.
    func testARestrictedChatPicksOnlyLocalModels() throws {
        for (current, restricted) in [(ChatAgent.pi, true), (.claudeCode, true), (.claudeCode, false)] {
            var chosen: [ModelChoice] = []
            var newChats = 0
            let columns = ModelColumns(
                choice: ModelChoice(agent: current, model: "", effort: ""),
                options: AgentOption.all(ChatAgent.all, accounts: [], models: ComposerSection.models),
                local: ComposerSection.local, newChat: restricted ? { newChats += 1 } : nil
            ) { choice, _ in chosen.append(choice) }
            let window = show(AnyView(columns.frame(width: 700, height: 300)))
            defer { close(window) }
            for x in stride(from: CGFloat(60), to: 660, by: 60) {
                for y in stride(from: CGFloat(30), to: 280, by: 10) {
                    try press(window, at: NSPoint(x: x, y: y))
                }
                settle(for: 0.02)
            }
            settle()
            XCTAssertFalse(chosen.isEmpty)
            if restricted {
                XCTAssertGreaterThan(newChats, 0)
                let away = ComposerSection.local.servers!.flatMap(\.models).filter { !$0.local }.map(\.choice)
                XCTAssertFalse(away.isEmpty)
                XCTAssertTrue(chosen.allSatisfy { $0.agent == .pi && !away.contains($0.model) }, "\(chosen)")
            } else {
                XCTAssertTrue(chosen.contains { $0.agent != .pi }, "the clicks reach the cloud models")
            }
        }
    }

    /// Restricted while a cloud agent's models are open in the picker, and on
    /// a device without Pi: neither leaves a cloud model to click.
    func testAPickerThatIsOpenLosesItsCloudModels() throws {
        for (current, local) in [(ChatAgent.pi, ComposerSection.local as LocalModels?), (.claudeCode, nil)] {
            var chosen: [ModelChoice] = []
            func columns(_ restricted: Bool) -> AnyView {
                AnyView(ModelColumns(
                    choice: ModelChoice(agent: current, model: "", effort: ""),
                    options: AgentOption.all(ChatAgent.all, accounts: [], models: ComposerSection.models),
                    local: local, newChat: restricted ? {} : nil
                ) { choice, _ in chosen.append(choice) }.frame(width: 700, height: 300))
            }
            func sweep(_ xs: StrideTo<CGFloat>) throws {
                for x in xs { for y in stride(from: CGFloat(30), to: 280, by: 10) { try press(window, at: NSPoint(x: x, y: y)) } }
                settle()
            }
            let window = show(columns(false))
            defer { close(window) }
            // Browse Claude Code, the first row, without picking a model.
            try press(window, at: NSPoint(x: 120, y: 245))
            settle()
            try XCTUnwrap(window.contentView as? NSHostingView<AnyView>).rootView = columns(true)
            settle()
            chosen = []
            try sweep(stride(from: 300, to: 660, by: 60))
            XCTAssertTrue(chosen.allSatisfy { $0.agent == .pi }, "\(chosen)")
            XCTAssertEqual(chosen.isEmpty, local == nil, "\(chosen)")
        }
    }

    private func chip(_ state: ModeState) -> AnyView {
        AnyView(ModeChip(
            state: state, pick: { self.picked.append($0) }, end: {}, leaveSandbox: { self.left.append($0) }
        ).frame(width: 500, height: 500))
    }

    private func show(_ state: ModeState) -> NSWindow { show(chip(state)) }

    private func show(_ view: AnyView) -> NSWindow {
        (picked, left) = ([], [])
        let window = KeyWindow(
            contentRect: NSRect(x: 0, y: 0, width: 500, height: 500), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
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

    private func settle(for seconds: TimeInterval) {
        RunLoop.main.run(until: Date().addingTimeInterval(seconds))
    }

    /// A click, `up` points from the window's lower edge or in its middle.
    private func click(_ window: NSWindow, up: CGFloat? = nil) throws {
        let size = try XCTUnwrap(window.contentView).frame.size
        try press(window, at: NSPoint(x: size.width / 2, y: up ?? size.height / 2))
        settle()
    }

    private func press(_ window: NSWindow, at: NSPoint) throws {
        // A scroller follows the mouse in a loop of its own, which never sees
        // the mouse go up here.
        if window.contentView?.hitTest(at) is NSScroller { return }
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)))
        }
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
