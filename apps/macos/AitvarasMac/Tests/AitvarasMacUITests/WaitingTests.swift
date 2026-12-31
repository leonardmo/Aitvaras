import AitvarasCore
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// Cards of other chats over the open one, and who the core hears is here
/// (#700). What counts as an answer is the core's (`tests/waiting_desk.rs`);
/// here: the app asks it before every answer.
@MainActor
final class WaitingTests: XCTestCase {
    private func source(_ cards: String...) -> WaitingModel.Source {
        let chats = cards.map { card in
            SubchatRow(
                chat: GallerySample.chat("chat \(card)", card, "bug", .needsYou).chat, step: "", urgency: 0, sinceMs: nil,
                cards: [TranscriptRow(seq: 1, item: approval(card), grouped: false, activity: nil, details: false)],
                approvals: [], proposals: [])
        }
        return WaitingModel.Source(
            places: [WaitingPlace(device: "server", name: "Home server", canAnswer: true, chats: chats, approvals: [])], open: nil)
    }

    private func approval(_ card: String) -> TranscriptItem {
        .approval(
            request: card, cardId: card, tool: "Bash", summary: "", detail: #"{"command":"ls"}"#, warnings: [],
            canAllowForProject: false, answered: false, actionable: true, reviewing: nil, blocked: nil, unreviewed: nil)
    }

    private func armed(_ model: WaitingModel) async throws -> WaitingShown {
        for _ in 0..<200 {
            if let shown = model.view.shown, shown.armed { return shown }
            try await Task.sleep(for: .milliseconds(25))
        }
        return try XCTUnwrap(nil, "the card never got ready")
    }

    func testACardAnswersOnceItHasShownAndOnlyOnce() async throws {
        let model = WaitingModel()
        model.update(source("a", "b"))
        XCTAssertEqual(model.view.bar, "2 chats need you")
        XCTAssertNil(model.view.shown)
        model.open()
        let first = try XCTUnwrap(model.view.shown)
        XCTAssertFalse(first.armed)
        XCTAssertFalse(model.takesAnswer(first.turn), "it just appeared under the pointer")
        // It gets ready by itself.
        let ready = try await armed(model)
        XCTAssertEqual(ready.turn, first.turn)
        XCTAssertTrue(model.takesAnswer(ready.turn))
        XCTAssertFalse(model.takesAnswer(ready.turn), "the second click of a double click")
    }

    /// The second click of a double click on Allow finds no button of the chat behind.
    func testTheChatBehindTakesNoClickRightAfterACard() async throws {
        let model = WaitingModel()
        model.update(source("a"))
        XCTAssertFalse(model.rests)
        model.open()
        XCTAssertFalse(model.rests)
        // Answered: the last card goes.
        model.update(source())
        XCTAssertNil(model.view.shown)
        XCTAssertTrue(model.rests)
        for _ in 0..<200 where model.rests { try await Task.sleep(for: .milliseconds(25)) }
        XCTAssertFalse(model.rests)
    }

    /// Esc closes an open card, never both it and the recording under it.
    func testEscapePutsTheCardAwayBeforeItDiscardsARecording() throws {
        let model = WaitingModel()
        model.update(source("a"))
        model.open()
        var discarded = 0
        let strip = DictationStrip(records: true, since: .now, discard: { discarded += 1 }, escape: { model.escape() })
        let escape = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil,
            characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))
        strip.discard(by: escape)
        XCTAssertNil(model.view.shown)
        XCTAssertEqual(discarded, 0)
        strip.discard(by: escape)
        XCTAssertEqual(discarded, 1)
        // The ✕ itself discards, whatever is open.
        model.open()
        strip.discard(by: nil)
        XCTAssertNotNil(model.view.shown)
        XCTAssertEqual(discarded, 2)
    }

    /// The number on the icon is the core's, also for what no bar shows.
    func testTheNumberCountsTheOpenChatOtherApprovalsAndDevices() {
        let model = WaitingModel()
        var now = source("a", "b")
        now.open = "chat a"
        now.places[0].approvals = ["a", "b", "of no chat"]
        now.devices = 1
        model.update(now)
        XCTAssertEqual(model.view.number, 4)
        now.places[0].canAnswer = false
        now.devices = 0
        model.update(now)
        XCTAssertEqual(model.view.number, 0)
    }

    func testAnAnswerToACardThatWasSwappedDoesntCount() async throws {
        let model = WaitingModel()
        model.update(source("a"))
        model.open()
        let seen = try await armed(model)
        model.update(source("b"))
        XCTAssertFalse(model.takesAnswer(seen.turn))
        if let now = model.view.shown { XCTAssertFalse(model.takesAnswer(now.turn)) }
        model.update(source())
        XCTAssertNil(model.view.shown)
        XCTAssertNil(model.view.bar)
    }

    /// The buttons ask right before they send.
    func testARefusedAnswerSendsNothing() throws {
        var allowed: [String] = []
        var actions = TranscriptActions()
        actions.approve = { card, _ in allowed.append(card) }
        let inputs = CardInputs()
        let content = try XCTUnwrap(TranscriptLayouts.card(approval("c"), actions: actions, inputs: inputs, count: { nil }))
        let allow = try XCTUnwrap(content.buttons.last)
        inputs.send(if: { false }, allow.action)
        XCTAssertEqual(allowed, [])
        XCTAssertFalse(inputs.sent, "it can still be answered")
        inputs.send(if: { true }, allow.action)
        inputs.send(if: { true }, allow.action)
        XCTAssertEqual(allowed, ["c"])
    }

    func testTheCardOnTopIsAnsweredOnItsOwnDevice() {
        let chat = GallerySample.chat("a", "a", "bug", .needsYou).chat
        let row = TranscriptRow(seq: 1, item: approval("c"), grouped: false, activity: nil, details: false)
        func place(_ device: String?) -> Place {
            SubchatCard(WaitingShown(
                turn: 1, device: device, deviceName: "x", chat: chat, card: .row(row: row), count: nil, armed: true,
                lookInMs: nil)).subchat.place
        }
        XCTAssertEqual(place("server"), .device("server"))
        XCTAssertEqual(place(nil), .mac)
    }

    /// Another server of the proposal got ready: what the user entered for
    /// the first one stays, though the card can't be answered for a moment.
    func testWhatWasEnteredStaysWhileTheCardChanges() {
        func shown(turn: UInt64, id: String = "p", revision: UInt32 = 1, status: String, device: String? = nil) -> String {
            let server = ProposalServerView(
                id: "s", name: "s", status: status, tools: [], hosted: false, needsSignIn: false, keys: [], otherKeys: [],
                hasKey: false, problem: nil)
            let proposal = ProposalView(
                id: id, revision: revision, status: "approved", mayRepeat: false, changes: [], fields: [], servers: [server])
            return SubchatCard(WaitingShown(
                turn: turn, device: device, deviceName: "x", chat: GallerySample.chat("a", "a", "bug", .needsYou).chat,
                card: .proposal(proposal: proposal), count: nil, armed: false, lookInMs: 800)).identity
        }
        let before = shown(turn: 1, status: "checking")
        XCTAssertEqual(before, shown(turn: 2, status: "ready"))
        XCTAssertNotEqual(before, shown(turn: 2, id: "q", status: "ready"))
        XCTAssertNotEqual(before, shown(turn: 2, revision: 2, status: "ready"), "other values")
        XCTAssertNotEqual(before, shown(turn: 2, status: "ready", device: "server"))
    }

    func testWhatWasEnteredStaysWhenTheCardIsPutAway() throws {
        let model = WaitingModel()
        model.update(source("a", "b"))
        model.open()
        let shown = try XCTUnwrap(model.view.shown)
        model.inputs(for: SubchatCard(shown)).typed["q"] = "A long answer"
        model.inputs(for: SubchatCard(shown)).marks["server"] = ["write": .critical]
        model.next()
        let second = try XCTUnwrap(model.view.shown)
        XCTAssertNil(model.inputs(for: SubchatCard(second)).typed["q"], "another card")
        model.close()
        model.update(source("b", "a"))
        XCTAssertEqual(model.inputs(for: SubchatCard(shown)).typed["q"], "A long answer")
        XCTAssertEqual(model.inputs(for: SubchatCard(shown)).marks["server"], ["write": .critical])
        // Answered elsewhere: nothing is kept for a card that is gone.
        model.update(source("b"))
        XCTAssertNil(model.inputs(for: SubchatCard(shown)).typed["q"])
    }

    /// The composer grows, or the answer does: the card scrolls, and is still
    /// the same one.
    func testTheCardStaysTheSameWhenItNoLongerFits() {
        var made = 0
        struct Probe: View {
            let made: () -> Void
            @State private var kept = 0
            var body: some View { Color.red.frame(height: 300).onAppear(perform: made) }
        }
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 300, height: 600), styleMask: [.borderless], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        var heights: [CGFloat] = []
        window.contentView = NSHostingView(rootView: VStack(spacing: 0) {
            FittingHeight { ScrollView { Probe { made += 1 } } }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { heights.append($0) }
            Spacer(minLength: 0)
        })
        func settle() {
            window.contentView?.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        settle()
        XCTAssertEqual(heights.last, 300, "no higher than the card")
        window.setContentSize(NSSize(width: 300, height: 120))
        settle()
        XCTAssertEqual(heights.last, 120)
        XCTAssertEqual(made, 1)
    }

    func testTheCoreHearsOfTheUserEveryFewSecondsAndWhenTheyLeave() {
        var told: [String] = []
        let presence = UserPresence(here: { told.append("here") }, left: { told.append("left") })
        for time in [10.0, 11, 14.9, 15] { presence.input(at: time) }
        XCTAssertEqual(told, ["here", "here"])
        presence.leave()
        presence.input(at: 15.5)
        XCTAssertEqual(told, ["here", "here", "left", "here"])
        // A long dictation counts, but not once the user left.
        presence.speaks(at: 17)
        presence.speaks(at: 21)
        XCTAssertEqual(told.count, 5)
        presence.leave()
        presence.speaks(at: 30)
        XCTAssertEqual(told.last, "left")
    }
}
