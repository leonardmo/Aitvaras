import AitvarasCore
import AitvarasTokens
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class TurnPanelTests: XCTestCase {
    private var time = Date(timeIntervalSince1970: 1_700_000_010)

    private func model(_ activity: TurnActivity) -> TurnPanelModel {
        TurnPanelModel(activity, clock: { self.time }, automatic: false)
    }

    private func working(_ entries: [ActivityEntry]) -> TurnActivity {
        GallerySample.activity(.working, entries: entries, narration: nil)
    }

    private func call(_ seq: UInt64, _ state: ToolRowState, detail: String = "") -> ActivityEntry {
        GallerySample.call(seq, .terminal, "Bash", "make", state, detail: detail)
    }

    private func after(_ seconds: Double, _ model: TurnPanelModel) {
        time.addTimeInterval(seconds)
        model.step()
    }

    // MARK: The stage

    func testACallShowsAndThenLandsAsABubble() {
        let model = model(working([]))
        model.update(working([call(1, .running)]))
        after(0.1, model)
        XCTAssertNil(model.live, "it may be over in a moment")
        after(0.5, model)
        XCTAssertEqual(model.live?.calls.map(\.seq), [1])
        model.update(working([call(1, .succeeded, detail: "ok")]))
        XCTAssertEqual(model.live?.calls.first?.detail, "ok")
        after(0.5, model)
        XCTAssertNotNil(model.live, "it stays long enough to read")
        after(1, model)
        XCTAssertNil(model.live)
        XCTAssertEqual(model.bubbles.map(\.symbol), ["terminal"])
    }

    func testAQuickCallOnlyLands() {
        let model = model(working([]))
        model.update(working([call(1, .succeeded)]))
        after(0.5, model)
        XCTAssertNil(model.live)
        XCTAssertEqual(model.bubbles.count, 1)
    }

    func testFastCallsShowAsOneBatch() {
        let model = model(working([]))
        let reads = (1...5).map { GallerySample.call($0, .read, "Read", "file\($0).rs") }
        model.update(working(reads + [call(6, .failed)]))
        after(0.1, model)
        XCTAssertEqual(model.live?.calls.count, 6)
        after(2, model)
        XCTAssertEqual(model.bubbles.map(\.count), [5, 1])
        XCTAssertEqual(model.bubbles.map(\.failed), [false, true])
    }

    func testTheEndOfTheTurnLandsEverything() {
        let model = model(working([]))
        model.update(working([call(1, .running), call(2, .running)]))
        after(0.1, model)
        model.update(GallerySample.activity(
            .stopped, entries: [call(1, .running), call(2, .running), call(3, .running)], narration: nil))
        XCTAssertNil(model.live)
        XCTAssertEqual(model.bubbles.reduce(0) { $0 + $1.count }, 3)
        XCTAssertFalse(model.step())
        XCTAssertEqual(model.title, "Stopped")
    }

    // MARK: Size and time

    func testARunningTurnIsOpenAndAnEarlierOneIsAPill() {
        XCTAssertTrue(model(working([])).isOpen)
        let earlier = model(GallerySample.activity(.finished, entries: [call(1, .succeeded)], narration: nil))
        XCTAssertFalse(earlier.isOpen)
        XCTAssertEqual(earlier.bubbles.count, 1)
        XCTAssertEqual(earlier.height, TurnPanelModel.pillHeight)
        var resized = 0
        earlier.resized = { resized += 1 }
        earlier.toggle()
        XCTAssertEqual(earlier.height, earlier.panelHeight)
        XCTAssertEqual(resized, 1)
    }

    func testOnlyThePlanChangesTheHeight() {
        var bare = working([])
        bare.steps = []
        let model = model(bare)
        var resized = 0
        model.resized = { resized += 1 }
        model.update(working([call(1, .running)]))
        XCTAssertEqual(resized, 1)
        after(1, model)
        model.update(working([call(1, .succeeded), call(2, .running)]))
        model.update(GallerySample.activity(.finished, entries: [], narration: "Finished: done."))
        XCTAssertEqual(resized, 1)
    }

    func testASmallTaskCannotOpen() {
        var small = working([])
        small.panel = false
        let model = model(small)
        model.toggle()
        XCTAssertFalse(model.isOpen)
    }

    /// Finding 5: only a turn that needs the user says so.
    func testOnlyAWaitingTurnSaysItWaits() {
        for phase: TurnPhase in [.working, .waiting, .finished, .stopped, .failed] {
            let title = model(GallerySample.activity(phase, entries: [], narration: nil)).title
            XCTAssertEqual(title == "Waiting for you", phase == .waiting, title)
        }
    }

    /// Finding 5: the compact card fills the width, and its button stays at
    /// the trailing edge, whatever the sentence.
    func testThePillFillsTheWidthWhateverItSays() throws {
        for narration in [nil, "Go.", String(repeating: "A long sentence. ", count: 20)] {
            let model = model(GallerySample.activity(
                .finished, entries: [call(1, .succeeded)], narration: narration))
            for width: CGFloat in [360, 900] {
                let image = try Snapshots.render(
                    TurnPanel(model: model).frame(height: model.height), width: width, dark: false)
                let edge = try Snapshots.render(
                    Color.white.frame(height: model.height), width: width, dark: false)
                // The capsule's middle line, close to its trailing end.
                let y = image.pixelsHigh / 2, x = image.pixelsWide - 12
                XCTAssertNotEqual(image.colorAt(x: x, y: y), edge.colorAt(x: x, y: y), "\(width) \(narration ?? "-")")
            }
        }
    }

    func testTheTimerLeavesOutWaiting() {
        var activity = working([])
        activity.startedMs = 1_700_000_000_000
        activity.waitedMs = 4_000
        let model = model(activity)
        XCTAssertEqual(model.elapsed(at: time), "0:06")
        XCTAssertEqual(model.meta(at: time), "2 of 4  0:06")
        activity.startedMs = nil
        model.update(activity)
        XCTAssertNil(model.elapsed(at: time), "an unknown time is left out")
        XCTAssertEqual(TurnPanelModel.minutes(-3), "0:00")
        XCTAssertEqual(TurnPanelModel.minutes(3_723), "62:03")
    }

    // MARK: In the transcript

    private func turn(_ seqs: ClosedRange<UInt64>, _ activity: TurnActivity?) -> [TranscriptRow] {
        seqs.map { seq in
            seq == seqs.lowerBound
                ? TranscriptRow(
                    seq: seq, item: .user(text: "Go", accepted: true, attachments: []), activity: activity)
                : TranscriptRow(seq: seq, item: tool(seq, outputLines: 3).item, grouped: true)
        }
    }

    func testGroupedRowsTakeNoRoom() throws {
        let h = TranscriptHarness()
        h.apply([.reset(
            rows: turn(1...20, working([])), total: 20, newer: 0, live: TranscriptLive(state: .running), streaming: nil)])
        let panel = try XCTUnwrap(h.controller.panels[1])
        XCTAssertGreaterThan(h.table.rect(ofRow: 0).height, panel.panelHeight)
        XCTAssertEqual(h.table.rect(ofRow: 7).height, 0, accuracy: 0.01)

        // News of the turn reaches the same panel, without a new row view.
        let view = h.table.view(atColumn: 0, row: 0, makeIfNecessary: true)
        var news = working([call(2, .succeeded)])
        news.narration = "Reading the test."
        h.apply([.update(rows: [turn(1...1, news)[0]])])
        XCTAssertTrue(h.controller.panels[1] === panel)
        XCTAssertEqual(panel.activity.narration, "Reading the test.")
        XCTAssertTrue(h.table.view(atColumn: 0, row: 0, makeIfNecessary: true) === view)

        let tall = h.table.rect(ofRow: 0).height
        panel.toggle()
        h.layout()
        XCTAssertEqual(tall - h.table.rect(ofRow: 0).height, panel.panelHeight - TurnPanelModel.pillHeight, accuracy: 1)
    }

    func testALongTurnLoadsTheRowsBeforeIt() {
        let h = TranscriptHarness(height: 900)
        var rows = turn(101...250, nil)
        rows[0].activity = working([])
        h.apply([.reset(rows: rows, total: 250, newer: 0, live: TranscriptLive(state: .running), streaming: nil)])
        XCTAssertEqual(h.requests.last, .tail(rows: TranscriptListController.tailRows * 2))
    }

    func testScrollingALongTurnKeepsEverythingInViewLoaded() throws {
        let h = TranscriptHarness(height: 900)
        // A screenful of messages, 400 hidden rows, and the answer in view.
        let rows = messages(1...60) + turn(61...460, working([])) + messages(461...463)
        h.apply([.reset(rows: rows, total: 463, newer: 0, live: TranscriptLive(state: .seen), streaming: nil)])
        h.userScroll(toTop: h.bottom - 30)
        guard case .around(let seq, let before, let after) = h.requests.last else { return XCTFail("\(h.requests)") }
        XCTAssertLessThan(seq, 61)
        XCTAssertGreaterThanOrEqual(seq + UInt64(after), 463)
        XCTAssertGreaterThanOrEqual(before, TranscriptListController.span)
    }

    func testAPanelStaysTheSameWhenItsRowLeavesTheWindow() throws {
        let h = TranscriptHarness()
        var rows = turn(101...120, nil)
        rows[0].grouped = true
        rows[0].item = rows[1].item
        rows[0].activity = working([])
        h.apply([.reset(rows: rows, total: 120, newer: 0, live: TranscriptLive(state: .running), streaming: nil)])
        let panel = try XCTUnwrap(h.controller.panels[101])
        panel.toggle()
        rows[1].activity = working([])
        h.apply([.trimFront(count: 1), .update(rows: [rows[1]])])
        XCTAssertTrue(h.controller.panels[102] === panel)
        XCTAssertFalse(panel.isOpen)
        let compact = h.table.rect(ofRow: 0).height
        panel.toggle()
        h.layout()
        XCTAssertGreaterThan(h.table.rect(ofRow: 0).height, compact)
    }

    func testAnOrdinaryTailStaysAsItIs() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(51...200), total: 200, newer: 0, live: TranscriptLive(state: .seen), streaming: nil)])
        XCTAssertTrue(h.requests.isEmpty)
    }
}
