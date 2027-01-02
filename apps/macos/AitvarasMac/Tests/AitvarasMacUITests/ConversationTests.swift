import AitvarasCore
import AitvarasTokens
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class ConversationTests: XCTestCase {
    func testWorkerChoicesDistinguishDevicesSharingAName() {
        let choices = ["abcdef01", "abcdef02"].map {
            WorkerChoice(device: $0, name: "Laptop", agent: .codex, model: "Example",
                         effort: "high", worktrees: true, online: true)
        }
        let labels = choices.map { WorkerStartCard.deviceLabel($0, among: choices) }
        XCTAssertEqual(Set(labels).count, 2)
        XCTAssertEqual(WorkerStartCard.deviceLabel(choices[0], among: [choices[0]]), "Laptop")
    }

    func testWorkerStartCardDoesNotSubmitOnDisplay() throws {
        let choice = WorkerChoice(device: "test", name: "Laptop", agent: .codex, model: "Example",
                                  effort: "high", worktrees: true, online: false)
        let edit = WorkerEdit(brief: "Check the totals", choice: 0, mode: .ask, worktree: true)
        for state in [WorkerState.draft, .waiting, .starting, .started, .failed] {
            let card = WorkerCard(id: "worker", creator: "creator", project: "project",
                                  reason: "The project is available on this device.",
                                  choices: [choice], edit: edit, state: state, allowAuto: false)
            let view = WorkerStartCard(card: card) { _ in XCTFail("No click") }
                .background(AitvarasTokens.Color.Surface.content)
            let image = try Snapshots.render(view, width: 460, dark: state == .waiting)
            XCTAssertGreaterThan(image.pixelsHigh, 0)
            if let dir = ProcessInfo.processInfo.environment["AITVARAS_SNAPSHOT_DIR"] {
                let output = URL(fileURLWithPath: dir, isDirectory: true)
                try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
                let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
                try png.write(to: output.appendingPathComponent("worker-\(state).png"))
            }
        }
    }

    /// One that is too old to work can't be put away.
    func testOutdatedAgentCard() {
        var answers: [Bool] = []
        for (card, titles) in zip(GallerySample.outdated, [["Not now", "Open Settings"], ["Open Settings"]]) {
            let content = OutdatedAgentCard(card: card) { answers.append($0) }.content
            XCTAssertEqual(content.buttons.map(\.title), titles)
            for button in content.buttons { button.action() }
        }
        XCTAssertEqual(answers, [false, true, true])
    }

    /// What starts the chat next (composer.md, "Starts by itself").
    func testWhatStartsAChatByItself() throws {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = try XCTUnwrap(TimeZone(identifier: "UTC"))
        func text(_ start: NextStart) -> String {
            start.text(now: now, calendar: utc, locale: Locale(identifier: "en_GB"))
        }
        func wakeUp(_ seconds: Double) -> NextStart { .wakeUp(dueMs: UInt64((now.timeIntervalSince1970 + seconds) * 1000)) }
        XCTAssertEqual(text(wakeUp(22_200)), "Continues by itself at 14:10")
        XCTAssertEqual(text(wakeUp(108_000)), "Continues by itself on Saturday at 14:00")
        XCTAssertEqual(text(wakeUp(-60)), "Continues by itself soon")
        XCTAssertEqual([text(.subchats(count: 1)), text(.subchats(count: 3))], ["Waiting for a subchat", "Waiting for 3 subchats"])
        XCTAssertEqual(text(.never), "This chat doesn't start by itself.")

        for start in [NextStart.subchats(count: 2), .never] {
            for dark in [false, true] {
                let row = NextStartRow(start: start, now: now, resume: {}, stop: {})
                let view = row.padding().background(AitvarasTokens.Color.Surface.content)
                XCTAssertGreaterThan(try Snapshots.render(view, width: 340, dark: dark).pixelsHigh, 0)
            }
        }
    }

    func testDisclosureAndCancel() throws {
        var cancelled: String?
        var opened = false
        let item = TranscriptItem.conversation(
            id: "sample", summary: "Request to Tests: queued", detail: "Check the results.",
            cancellable: true)
        let actions = TranscriptActions(cancelMessage: { cancelled = $0 })
        let folded = TranscriptLayouts.layout(item, actions: actions) { opened = true }
        XCTAssertEqual(folded.parts.count, 1)
        guard case .line(let line) = folded.parts.first else { return XCTFail("Missing header") }
        line.button?.action()
        XCTAssertTrue(opened)
        let expanded = TranscriptLayouts.layout(item, actions: actions, expanded: opened)
        XCTAssertGreaterThan(expanded.height(width: 420), folded.height(width: 420))
        guard case .buttons(let buttons) = expanded.parts.last else { return XCTFail("Missing cancel") }
        buttons.first?.action()
        XCTAssertEqual(cancelled, "sample")
        let received = TranscriptItem.conversation(
            id: "reply", summary: "Received by agent · Reply from Tests", detail: "Both checks passed.",
            cancellable: false)
        XCTAssertEqual(TranscriptLayouts.layout(received, actions: actions, expanded: true).parts.count, 2)
        for dark in [false, true] {
            let view = TranscriptSample(items: [item, received], width: 420)
                .background(AitvarasTokens.Color.Surface.content)
            let image = try Snapshots.render(view, width: 420, dark: dark)
            XCTAssertGreaterThan(image.pixelsHigh, 0)
        }
    }
}
