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
            places: [WaitingPlace(device: "server", name: "Home server", canAnswer: true, chats: chats)], open: nil)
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

    func testTheCoreHearsOfTheUserEveryFewSecondsAndWhenTheyLeave() {
        var told: [String] = []
        let presence = UserPresence(here: { told.append("here") }, left: { told.append("left") })
        for time in [10.0, 11, 14.9, 15] { presence.input(at: time) }
        XCTAssertEqual(told, ["here", "here"])
        presence.leave()
        presence.input(at: 15.5)
        XCTAssertEqual(told, ["here", "here", "left", "here"])
    }
}
