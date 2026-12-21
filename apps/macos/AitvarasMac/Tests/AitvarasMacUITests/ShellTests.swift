import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class ShellTests: XCTestCase {
    private var defaults = UserDefaults()
    private let suite = "ShellTests"

    override func setUp() async throws {
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defaults.removePersistentDomain(forName: suite)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
    }

    // MARK: Appearance

    func testTheAppearanceIsKept() {
        var applied: [NSAppearance?] = []
        let appearance = Appearance(defaults: defaults) { applied.append($0) }
        XCTAssertEqual(appearance.mode, .system)
        appearance.switchMode(from: false)
        appearance.backdrop = .sea
        XCTAssertEqual(applied.last??.name, .darkAqua)
        let next = Appearance(defaults: defaults) { _ in }
        XCTAssertEqual(next.mode, .dark)
        XCTAssertEqual(next.backdrop, .sea)
    }

    func testBrokenAppearanceSettingsFallBack() {
        defaults.set("plaid", forKey: "appearance.mode")
        defaults.set("tartan", forKey: "appearance.backdrop")
        defaults.set(["red", "8296FF"], forKey: "appearance.backdropColors")
        let appearance = Appearance(defaults: defaults) { _ in }
        XCTAssertEqual(appearance.mode, .system)
        XCTAssertEqual(appearance.backdrop, .dusk)
        XCTAssertEqual(appearance.gradient(.custom).stops.count, 2)
    }

    func testColorsSurviveTheirHexForm() {
        XCTAssertEqual(Color(hex: "8296FF")?.hex, "8296FF")
        XCTAssertNil(Color(hex: "8296F"))
        XCTAssertNil(Color(hex: "nothex"))
    }

    func testTheSidebarKeepsAUsableWidth() {
        let appearance = Appearance(defaults: defaults) { _ in }
        appearance.setSidebarWidth(10)
        XCTAssertEqual(appearance.sidebarWidth, AitvarasTokens.Layout.sidebarWidthMin)
        appearance.setSidebarWidth(5000)
        XCTAssertEqual(appearance.sidebarWidth, AitvarasTokens.Layout.sidebarWidth * 1.5)
    }

    /// L1/L2: the sidebar folds into the rail when the content would get
    /// narrower than its minimum, and unfolds at the same width.
    func testTheSidebarFoldsWhereTheContentWouldGetTooNarrow() {
        let appearance = Appearance(defaults: defaults) { _ in }
        let edge = appearance.sidebarWidth + AitvarasTokens.Layout.contentMinWidth
        XCTAssertFalse(appearance.folds(windowWidth: edge))
        XCTAssertTrue(appearance.folds(windowWidth: edge - 1))
        XCTAssertTrue(appearance.folds(windowWidth: AitvarasTokens.Layout.windowMinWidth))
        // The window's minimum still fits the rail and the content.
        XCTAssertGreaterThanOrEqual(
            AitvarasTokens.Layout.windowMinWidth,
            AitvarasTokens.Layout.railWidth + AitvarasTokens.Layout.contentMinWidth - 1)
        appearance.sidebarShown = false
        XCTAssertTrue(appearance.folds(windowWidth: 5000))
    }

    /// The minimum holds once the window is on screen, where SwiftUI's
    /// hosting controller resets `contentMinSize` to zero.
    func testTheShownWindowKeepsItsMinimumSize() {
        let window = NSWindow.shell(title: "Test", content: PaneHeader("Test").frame(maxHeight: .infinity))
        defer { window.close() }
        window.orderFront(nil)
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        window.setContentSize(NSSize(width: 300, height: 200))
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        XCTAssertEqual(window.contentView?.frame.size, NSWindow.minimumSize)
    }

    /// The sidebar button always brings the full sidebar back, whoever
    /// folded it: hidden by hand, by a narrow window, or by hand and then
    /// narrowed. The window grows when there's no room.
    func testTheSidebarButtonAlwaysBringsTheSidebarBack() {
        let needed = AitvarasTokens.Layout.sidebarWidth + AitvarasTokens.Layout.contentMinWidth
        for (hidden, start) in [(true, 1100.0), (false, 740.0), (true, 740.0)] {
            let appearance = Appearance(defaults: defaults) { _ in }
            appearance.sidebarShown = !hidden
            var width = start
            appearance.growWindow = { width = max(width, $0); return true }
            XCTAssertTrue(appearance.folds(windowWidth: width))
            appearance.toggleSidebar(folded: true)
            XCTAssertFalse(appearance.folds(windowWidth: width), "hidden \(hidden) at \(start)")
            XCTAssertEqual(width, max(start, needed))
            XCTAssertFalse(appearance.peeking)
            appearance.toggleSidebar(folded: false)
            XCTAssertTrue(appearance.folds(windowWidth: 5000))
        }
        // A window that can't grow opens the bar instead.
        let appearance = Appearance(defaults: defaults) { _ in }
        appearance.growWindow = { _ in false }
        appearance.toggleSidebar(folded: true)
        XCTAssertTrue(appearance.peeking)
        appearance.endPeek()
    }

    /// The real window grows to fit the sidebar.
    func testTheSidebarButtonGrowsTheWindow() throws {
        let appearance = Appearance(defaults: defaults) { _ in }
        let window = NSWindow.shell(title: "Test", content: WindowShell(appearance: appearance) {
            Color.clear
        } rail: { Color.clear } list: { Color.clear } content: { Color.clear })
        defer { window.close() }
        window.orderFront(nil)
        window.setContentSize(NSWindow.minimumSize)
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        let width = { window.contentView?.frame.width ?? 0 }
        XCTAssertTrue(appearance.folds(windowWidth: width()))
        try XCTSkipIf((window.screen?.visibleFrame.width ?? 0) < 1000, "needs a display with room")
        appearance.toggleSidebar(folded: true)
        XCTAssertFalse(appearance.folds(windowWidth: width()))
    }

    /// The bar opens at once and closes when the pointer is elsewhere, also
    /// when no exit event came; not while a name is typed in it.
    func testTheOpenBarFollowsThePointer() async throws {
        let appearance = Appearance(defaults: defaults) { _ in }
        var inside = true
        appearance.pointerOnBar = { inside }
        appearance.hoverFloating()
        XCTAssertTrue(appearance.peeking)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertTrue(appearance.peeking)
        appearance.holdFloating(true)
        inside = false
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertTrue(appearance.peeking, "a name is being typed")
        appearance.holdFloating(false)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertFalse(appearance.peeking)
    }

    func testTheChatTextSizeStepsWithinItsRangeAndIsKept() {
        let appearance = Appearance(defaults: defaults) { _ in }
        XCTAssertEqual(appearance.chatSize, AitvarasTokens.Chat.size)
        var posted = 0
        let observer = NotificationCenter.default.addObserver(
            forName: Appearance.chatSizeChanged, object: appearance, queue: nil) { _ in posted += 1 }
        defer { NotificationCenter.default.removeObserver(observer) }
        appearance.makeChatTextBigger()
        XCTAssertEqual(appearance.chatSize, AitvarasTokens.Chat.size + AitvarasTokens.Chat.sizeStep)
        for _ in 0..<40 { appearance.makeChatTextBigger() }
        XCTAssertEqual(appearance.chatSize, AitvarasTokens.Chat.sizeMax)
        for _ in 0..<40 { appearance.makeChatTextSmaller() }
        XCTAssertEqual(appearance.chatSize, AitvarasTokens.Chat.sizeMin)
        // Steps past the ends change nothing, so nothing re-measures.
        let steps = posted
        appearance.makeChatTextSmaller()
        XCTAssertEqual(posted, steps)
        appearance.chatSize = 15.4
        XCTAssertEqual(appearance.chatSize, 15, "whole points")
        XCTAssertEqual(Appearance(defaults: defaults) { _ in }.chatSize, 15)
        appearance.resetChatTextSize()
        XCTAssertEqual(appearance.chatSize, AitvarasTokens.Chat.size)
    }

    func testABrokenChatTextSizeFallsBack() {
        defaults.set(400.0, forKey: "appearance.chatTextSize")
        XCTAssertEqual(Appearance(defaults: defaults) { _ in }.chatSize, AitvarasTokens.Chat.sizeMax)
        defaults.set("big", forKey: "appearance.chatTextSize")
        XCTAssertEqual(Appearance(defaults: defaults) { _ in }.chatSize, AitvarasTokens.Chat.size)
    }

    // MARK: Sidebar

    func testACollapsedFolderShowsItsLoudestState() {
        let folders = GallerySample.sidebar.projects
        XCTAssertEqual(folders.map(\.loudest), [.needsYou, .failed, .needsYou, .seen])
    }

    func testAMovingChatHasNoDot() {
        XCTAssertEqual(DotState(.moving), .seen)
        XCTAssertEqual(DotState(.needsYou), .needsYou)
    }

    func testAWaitingRowMovesOnlyWhenAllowed() {
        let view = NeedsYouView()
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 30), styleMask: [.borderless],
            backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = view
        view.layout()
        XCTAssertEqual(view.runningAnimations, [])
        view.moves = true
        XCTAssertEqual(view.runningAnimations, ["drift", "flash", "breath"])
        // The flashes only announce it; a resize doesn't repeat them.
        view.frame.size.width = 240
        view.layout()
        XCTAssertEqual(view.runningAnimations, ["drift", "breath"])
        view.moves = false
        XCTAssertEqual(view.runningAnimations, [])
    }

    // MARK: The user's message

    private func bubble(_ text: String) -> RowLayout {
        TranscriptLayouts.layout(
            .user(text: text, accepted: true, attachments: []), actions: TranscriptActions())
    }

    func testAShortMessageIsAsWideAsItsTextAtTheTrailingEdge() {
        let layout = bubble("Hi")
        let frame = layout.blockFrame(in: CGSize(width: 900, height: layout.height(width: 900)))
        let column = RowLayout.column(in: 900)
        XCTAssertLessThan(frame.width, 80)
        XCTAssertEqual(frame.maxX, column.x + column.width, accuracy: 0.5)
    }

    func testAnAttachedFileWidensTheBubbleNoMoreThanItNeeds() {
        let button = RowButton(title: "notes.txt", kind: .normal) {}
        let layout = RowLayout(style: .bubble, parts: [.text(RowStyle.body("Hi")), .buttons([button])])
        let frame = layout.blockFrame(in: CGSize(width: 900, height: layout.height(width: 900)))
        XCTAssertGreaterThan(frame.width, 60)
        XCTAssertLessThan(frame.width, 200)
    }

    func testALongMessageWrapsAtItsWidestAndIsDrawnInFull() {
        let layout = bubble(String(repeating: "long message ", count: 60))
        for width in [300, 600, 1200] as [CGFloat] {
            let height = layout.height(width: width)
            let frame = layout.blockFrame(in: CGSize(width: width, height: height))
            let column = RowLayout.column(in: width)
            XCTAssertLessThanOrEqual(frame.width, column.width * RowLayout.bubbleShare + 0.5)
            let text = layout.height(of: layout.parts[0], width: layout.contentWidth(in: width))
            XCTAssertEqual(frame.height, text + 2 * RowLayout.bubblePadding.height, accuracy: 1)
        }
    }
}
