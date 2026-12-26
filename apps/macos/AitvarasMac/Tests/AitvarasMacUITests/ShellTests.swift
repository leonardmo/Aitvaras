import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class ShellTests: XCTestCase {
    private var defaults = UserDefaults()
    /// Its own per process: parallel test runs share nothing.
    private let suite = "ShellTests-\(ProcessInfo.processInfo.processIdentifier)"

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

    /// With room the button shows and hides the sidebar. Without room there
    /// is no button, the shortcut opens the bar, and the user's choice for a
    /// wider window stays.
    func testTheSidebarButtonFollowsTheWindowsRoom() {
        let needed = AitvarasTokens.Layout.sidebarWidth + AitvarasTokens.Layout.contentMinWidth
        for shown in [true, false] {
            let appearance = Appearance(defaults: defaults) { _ in }
            appearance.sidebarShown = shown
            XCTAssertFalse(appearance.sidebarFits(windowWidth: needed - 1))
            appearance.toggleSidebar(windowWidth: needed - 1)
            XCTAssertTrue(appearance.peeking)
            appearance.toggleSidebar(windowWidth: needed - 1)
            XCTAssertFalse(appearance.peeking)
            XCTAssertEqual(appearance.sidebarShown, shown)

            XCTAssertTrue(appearance.sidebarFits(windowWidth: needed))
            XCTAssertEqual(appearance.folds(windowWidth: needed), !shown)
            appearance.toggleSidebar(windowWidth: needed)
            XCTAssertEqual(appearance.folds(windowWidth: needed), shown)
        }
    }

    /// No button in the app changes the window's size.
    func testTheSidebarButtonLeavesTheWindowAlone() {
        let appearance = Appearance(defaults: defaults) { _ in }
        let window = NSWindow.shell(title: "Test", content: WindowShell(appearance: appearance) {
            Color.clear
        } rail: { Color.clear } list: { Color.clear } content: { Color.clear })
        defer { window.close() }
        window.orderFront(nil)
        for width in [AitvarasTokens.Layout.windowMinWidth, 1000] {
            window.setContentSize(NSSize(width: width, height: 600))
            RunLoop.main.run(until: Date().addingTimeInterval(0.1))
            let before = window.frame
            appearance.toggleSidebar(windowWidth: width)
            RunLoop.main.run(until: Date().addingTimeInterval(0.4))
            XCTAssertEqual(window.frame, before)
            appearance.endPeek()
        }
    }

    /// The bar opens at once and closes when the pointer is elsewhere, also
    /// when no exit event came; not while a name is typed in it. Counted in
    /// looks at the pointer, not in time: a busy machine looks later.
    func testTheOpenBarFollowsThePointer() async throws {
        let appearance = Appearance(defaults: defaults) { _ in }
        var inside = true
        appearance.pointerOnBar = { inside }
        var looks = 0
        appearance.untilNextLook = {
            looks += 1
            try? await Task.sleep(for: .milliseconds(1))
        }
        /// Until `count` more looks were asked for, or the bar closed. The
        /// last one may still wait, so all but one have happened.
        func wait(looks count: Int) async throws {
            let target = looks + count
            let deadline = ContinuousClock.now + .seconds(20)
            while looks < target, appearance.peeking {
                guard ContinuousClock.now < deadline else { return XCTFail("the bar stopped looking") }
                try await Task.sleep(for: .milliseconds(1))
            }
        }

        appearance.hoverFloating()
        XCTAssertTrue(appearance.peeking)
        try await wait(looks: 6)
        XCTAssertTrue(appearance.peeking)
        appearance.holdFloating(true)
        inside = false
        try await wait(looks: 6)
        XCTAssertTrue(appearance.peeking, "a name is being typed")
        appearance.holdFloating(false)
        let released = looks
        try await wait(looks: 6)
        XCTAssertFalse(appearance.peeking)
        // One look was already waiting, so this is the third.
        XCTAssertEqual(looks, released + 2, "a beat outside, counted from the release")
    }

    /// With the app's own wait between looks. The deadline is only for a bar
    /// that never closes; a busy machine may need seconds.
    func testTheOpenBarClosesByItself() async throws {
        let appearance = Appearance(defaults: defaults) { _ in }
        appearance.pointerOnBar = { false }
        appearance.hoverFloating()
        XCTAssertTrue(appearance.peeking)
        let deadline = ContinuousClock.now + .seconds(20)
        while appearance.peeking, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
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

    func testAFoldedProjectShowsItsMostUrgentStatus() {
        let folders = GallerySample.sidebar.projects
        XCTAssertEqual(folders.map(\.status?.kind), [.needsYou, .failed, .needsYou, .running, nil])
        XCTAssertEqual(
            folders.map(\.status?.text),
            ["1 chat needs you", "1 chat failed", "1 chat needs you", "2 chats are running", nil])
        XCTAssertEqual(folders.map(\.running), [1, 0, 0, 2, 0])
        XCTAssertEqual(folders.map(\.waiting), [1, 0, 1, 0, 0])
        XCTAssertEqual(ActiveCount(running: 2, waiting: 1).words, "1 waiting, 2 running")
    }

    func testAProjectsCircleLooksLikeItsChatsMarks() {
        let project = { (chat: ChatSummary) in
            SidebarModel.Project(row: GallerySample.sidebar.projects[0].row, chats: [PlacedChat(place: .mac, chat: chat)])
        }
        let some = GallerySample.sidebar.projects[0].chats[0].chat
        for state in [ChatState.running, .needsYou, .finished, .failed, .moving, .seen] {
            var chat = some
            chat.state = state
            XCTAssertEqual(DotState(project(chat).status?.kind), chat.dot, "\(state)")
        }
        var chat = some
        chat.state = .running
        chat.stuck = .network
        XCTAssertEqual(DotState(project(chat).status?.kind), .stuck)
        chat.proposalWaits = true
        XCTAssertEqual(DotState(project(chat).status?.kind), .needsYou)
        // Quiet, though the chat itself has a gray dot.
        chat = some
        chat.state = .stopped
        XCTAssertNil(project(chat).status)
    }

    func testArchivedChatsAndThoseOutOfReachCountForNothing() {
        var archived = GallerySample.sidebar.projects[0].chats[1].chat
        archived.archived = true
        let running = GallerySample.sidebar.projects[0].chats[0].chat
        let here = PlacedChat(place: .mac, chat: archived)
        let far = PlacedChat(place: .device("server"), chat: running)
        let copy = PlacedChat(
            place: .device("server"), chat: running,
            mirror: MirroredChat(chat: running, owner: "server", ownerName: "Server", branch: nil))
        let row = GallerySample.sidebar.projects[0].row
        XCTAssertEqual(SidebarModel.Project(row: row, chats: [here, far]).running, 1)
        for project in [
            SidebarModel.Project(row: row, chats: [here, far], away: [far.id]),
            SidebarModel.Project(row: row, chats: [here, copy]),
        ] {
            XCTAssertNil(project.status)
            XCTAssertEqual([project.running, project.waiting], [0, 0])
        }
    }

    func testAProjectWithoutAKnownIconShowsAFolder() {
        let icon = { (glyph: String) in
            ProjectRow(
                id: "p", name: "P", isGeneral: false, folder: nil, mode: nil, storage: nil, runsOn: nil,
                mirrors: nil, glyph: glyph).icon
        }
        XCTAssertEqual(icon("trip"), .trip)
        // An older device sends none, a newer one may know more.
        XCTAssertEqual(icon(""), .folder)
        XCTAssertEqual(icon("from-the-future"), .folder)
        // A chat never looks like a project.
        XCTAssertFalse(GlyphPicker(selected: nil) { _ in }.glyphs.contains(.folder))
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

    func testAMessageReadInsideATurnSaysDelivered() {
        let read = TranscriptLayouts.layout(
            .user(text: "Also this", accepted: true, attachments: [], intoTurn: true), actions: TranscriptActions())
        guard case .text(let last) = read.parts.last else { return XCTFail("a line of text") }
        XCTAssertEqual(last.string, "Delivered")
        XCTAssertEqual(TranscriptSelection.plain(last), "", "it isn't part of the message")
        XCTAssertEqual(read.parts.count, 2)
        XCTAssertEqual(bubble("Also this").parts.count, 1, "a turn's own message says nothing")
    }

    func testWhatSendDoesWhileATurnRuns() {
        let takes = TurnSend(takesMessages: true)
        XCTAssertEqual(takes.placeholder, "Message the agent while it works")
        XCTAssertEqual(takes.label, "Send")
        XCTAssertTrue(takes.offersAfterTurn)
        // An agent that can't: Send queues, and the only other way stops it.
        let queues = TurnSend(takesMessages: false)
        XCTAssertEqual(queues.placeholder, "Queue a message for after this turn")
        XCTAssertEqual(queues.label, "Queue")
        XCTAssertFalse(queues.offersAfterTurn)
    }

    func testOptionReturnSendsAfterTheTurnOnlyWhileOneTakesMessages() {
        var (sent, after) = (0, 0)
        func press(_ selector: Selector, afterTurn: (() -> Void)?) -> Bool {
            let editor = ComposerEditor(
                text: .constant("Hi"), focusRequest: 0, submit: { sent += 1 }, submitAfterTurn: afterTurn,
                pasteFiles: { _ in false }, pastePicture: { _ in false })
            return editor.makeCoordinator().textView(NSTextView(), doCommandBy: selector)
        }
        let optionReturn = #selector(NSResponder.insertNewlineIgnoringFieldEditor(_:))
        XCTAssertTrue(press(#selector(NSResponder.insertNewline(_:)), afterTurn: { after += 1 }))
        XCTAssertTrue(press(optionReturn, afterTurn: { after += 1 }))
        XCTAssertEqual([sent, after], [1, 1])
        XCTAssertFalse(press(optionReturn, afterTurn: nil), "a new line, as everywhere else")
        XCTAssertEqual([sent, after], [1, 1])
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
