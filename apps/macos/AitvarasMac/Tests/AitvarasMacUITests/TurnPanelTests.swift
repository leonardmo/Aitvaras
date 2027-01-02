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

    // MARK: The box

    /// Its lines ended the app when a late report left fewer facts than were drawn.
    func testTheBoxStaysWhileItsFactsGetFewer() async {
        func done(_ files: Int) -> TurnActivity {
            var activity = GallerySample.activity(.finished, steps: 4, entries: [call(1, .succeeded)], narration: nil)
            activity.files = UInt32(files)
            activity.changes = (0..<files).map { FileChange(path: "file\($0).rs", added: 1, removed: 0) }
            return activity
        }
        let model = model(done(4))
        let host = NSHostingView(rootView: TurnSummary(model: model).frame(width: 600))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 400), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderFrontRegardless()
        defer { window.close() }
        var heights: [CGFloat] = []
        for files in [4, 3, 1, 0, 4, 0] {
            model.update(done(files))
            try? await Task.sleep(for: .milliseconds(50))
            host.layoutSubtreeIfNeeded()
            heights.append(host.fittingSize.height)
        }
        XCTAssertEqual(heights[0], heights[4])
        XCTAssertEqual(heights[3], heights[5])
        XCTAssertEqual(heights[..<4].sorted(by: >), Array(heights[..<4]))
        XCTAssertEqual(Set(heights).count, 4, "every list shows all its lines")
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
        XCTAssertEqual(model.title(at: time), "Stopped")
    }

    // MARK: Once, and only while it is watched

    func testWhatWasThereIsNotNewAndWhatComesIsOnce() {
        let model = model(working([call(1, .succeeded), call(2, .running)]))
        XCTAssertEqual(model.bubbles.count, 1)
        XCTAssertFalse(model.isNew(model.bubbles[0].arrived), "it was there from the start")
        XCTAssertNotNil(model.live)
        XCTAssertFalse(model.isNew(model.live?.arrived))
        model.update(working([call(1, .succeeded), call(2, .succeeded), call(3, .succeeded)]))
        after(2, model)
        XCTAssertTrue(model.isNew(model.bubbles[1].arrived))
        after(0.6, model)
        XCTAssertFalse(model.isNew(model.bubbles[1].arrived), "nobody drew it in time")
        XCTAssertTrue(model.isNew(model.bubbles[2].arrived), "it came just now")
    }

    func testARunningTurnRemembersHowItWasLeft() {
        let memory = PanelMemory()
        var turn = working([call(1, .succeeded)])
        func open() -> TurnPanelModel { TurnPanelModel(turn, memory: memory, clock: { self.time }, automatic: false) }
        let first = open()
        first.toggle()
        let since = first.idleSince
        time.addTimeInterval(60)
        XCTAssertFalse(open().isOpen)
        XCTAssertEqual(open().idleSince, since, "it still thinks")
        // Calls came meanwhile: they ended nobody knows when.
        turn = working([call(1, .succeeded), call(2, .succeeded)])
        XCTAssertFalse(open().isOpen)
        XCTAssertEqual(open().idleSince, time)
        // The next turn is another one.
        turn.startedMs = 1_700_000_050_000
        XCTAssertTrue(open().isOpen)
    }

    /// The call that ran when the user left ended at a time nobody told.
    func testAwayWhileACallEndsStartsThinkingAnew() {
        let memory = PanelMemory()
        func open(_ state: ToolRowState) -> TurnPanelModel {
            TurnPanelModel(
                working([call(1, .succeeded), call(2, state)]), memory: memory, clock: { self.time }, automatic: false)
        }
        _ = open(.running)
        time.addTimeInterval(180)
        XCTAssertEqual(open(.succeeded).idleSince, time)
    }

    /// A call that waited for approval landed already, but it is not over.
    func testAwayWhileAnApprovedCallRunsStartsThinkingAnew() {
        let memory = PanelMemory()
        func turn(_ state: ToolRowState) -> TurnActivity { working([call(1, .succeeded), call(2, state)]) }
        let model = TurnPanelModel(
            turn(.waitingForApproval), memory: memory, clock: { self.time }, automatic: false)
        model.update(turn(.running))
        time.addTimeInterval(180)
        let back = TurnPanelModel(turn(.succeeded), memory: memory, clock: { self.time }, automatic: false)
        XCTAssertEqual(back.idleSince, time)
    }

    /// Its view landed while it waited for the user; once allowed it runs in
    /// one again, and keeps its one bubble.
    func testAnApprovedCallGetsItsViewAgain() {
        let memory = PanelMemory()
        func turn(_ state: ToolRowState) -> TurnActivity { working([call(1, state)]) }
        let model = TurnPanelModel(working([]), memory: memory, clock: { self.time }, automatic: false)
        model.update(turn(.running))
        after(0.5, model)
        model.update(turn(.waitingForApproval))
        after(3, model)
        XCTAssertNil(model.live)
        XCTAssertEqual(model.bubbles.count, 1)
        after(60, model)
        model.update(turn(.running))
        after(0.5, model)
        XCTAssertEqual(model.live?.calls.map(\.seq), [1])
        time.addTimeInterval(180)
        model.update(turn(.failed))
        after(0, model)
        XCTAssertNil(model.live)
        XCTAssertEqual(model.idleSince, time, "thinking starts after it")
        XCTAssertEqual(model.bubbles.map(\.count), [1])
        XCTAssertEqual(model.bubbles.map(\.failed), [true])
        let ended = time
        time.addTimeInterval(5)
        XCTAssertEqual(
            TurnPanelModel(turn(.failed), memory: memory, clock: { self.time }, automatic: false).idleSince, ended)
    }

    func testARefusedCallEndsWithTheAnswer() {
        let model = model(working([call(1, .succeeded), call(2, .waitingForApproval)]))
        time.addTimeInterval(60)
        model.update(working([call(1, .succeeded), call(2, .failed)]))
        XCTAssertNil(model.live)
        XCTAssertEqual(model.idleSince, time)
        XCTAssertFalse(model.step(), "nothing to show")
    }

    func testAChatOpenedAgainKeepsItsPanelClosed() throws {
        let memory = PanelMemory()
        func open() throws -> TurnPanelModel {
            let controller = TranscriptListController(request: { _ in }, motion: .instant, panels: memory)
            controller.apply([reset(work(1...4, below: 4))])
            return try XCTUnwrap(controller.panels[1])
        }
        let first = try open()
        XCTAssertTrue(first.isOpen)
        first.toggle()
        XCTAssertFalse(try open().isOpen)
    }

    /// Too short for a live view, but thinking starts after it all the same.
    func testThinkingStartsAfterAQuickCall() {
        let model = model(working([]))
        time.addTimeInterval(60)
        model.update(working([call(1, .succeeded)]))
        after(0.5, model)
        XCTAssertEqual(model.idleSince, time)
    }

    func testAChatKeepsItsPanelMemory() async throws {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-panel-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        let first = session.panelMemory(.chat("a"))
        XCTAssertTrue(session.panelMemory(.chat("a")) === first)
        XCTAssertFalse(session.panelMemory(.chat("b")) === first)
        await session.close()
    }

    /// The first picture of a panel that comes back is already whole; of
    /// what comes just now, the circle and the view are still on their way.
    func testAPanelThatComesBackIsDrawnWholeAtOnce() throws {
        func dark(_ model: TurnPanelModel) throws -> Int {
            let view = NSHostingView(rootView: TurnPanel(model: model))
            view.frame = NSRect(x: 0, y: 0, width: 600, height: model.height)
            let window = NSWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: .aqua)
            window.isReleasedWhenClosed = false
            window.contentView = view
            view.layoutSubtreeIfNeeded()
            let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: rep)
            var count = 0
            for y in stride(from: 0, to: rep.pixelsHigh, by: 4) {
                for x in stride(from: 0, to: rep.pixelsWide, by: 4) {
                    if let color = rep.colorAt(x: x, y: y), color.alphaComponent > 0.9, color.brightnessComponent < 0.35 { count += 1 }
                }
            }
            return count
        }
        let turn = working([call(1, .succeeded), call(2, .running)])
        let back = try dark(model(turn))
        let fresh = model(working([]))
        fresh.update(turn)
        after(0.1, fresh)
        let arriving = try dark(fresh)
        XCTAssertGreaterThan(back, 1_000, "the terminal is there")
        XCTAssertLessThan(arriving, back / 2, "it is still opening")
    }

    func testATurnThatEndsIsForgotten() {
        let memory = PanelMemory()
        let turn = working([])
        let model = TurnPanelModel(turn, memory: memory, clock: { self.time }, automatic: false)
        model.toggle()
        model.update(GallerySample.activity(.finished, entries: [], narration: nil))
        XCTAssertNil(memory.panel(of: turn))
    }

    /// A pill nobody closed opens once the turn has a panel, also when that
    /// came while the user looked elsewhere.
    func testATurnThatWasTooSmallOpensLater() {
        let memory = PanelMemory()
        var turn = working([])
        turn.panel = false
        XCTAssertFalse(TurnPanelModel(turn, memory: memory, clock: { self.time }, automatic: false).isOpen)
        turn.panel = true
        XCTAssertTrue(TurnPanelModel(turn, memory: memory, clock: { self.time }, automatic: false).isOpen)
    }

    // MARK: Ground

    func testABubbleKeepsItsActionsGround() {
        let model = model(working([]))
        model.update(working([call(1, .succeeded, detail: "ok"), GallerySample.call(2, .read, "Read", "a.rs")]))
        after(0.1, model)
        XCTAssertEqual(model.live?.dark, false, "a mixed batch")
        after(2, model)
        XCTAssertEqual(model.bubbles.map(\.dark), [true, false])
        model.update(working([call(1, .succeeded), call(3, .running), call(4, .running)]))
        after(0.1, model)
        XCTAssertEqual(model.live?.dark, true, "commands only")
    }

    // MARK: Is it really working?

    private func stuck(_ kind: StuckKind, _ note: String? = nil) -> TurnActivity {
        var turn = working([])
        turn.stuck = TurnStuck(kind: kind, sinceMs: UInt64(time.timeIntervalSince1970 * 1000) - 134_000, note: note)
        return turn
    }

    func testASilentAgentCountsUpUntilItSaysSomething() {
        let model = model(working([]))
        model.stopAndContinue = {}
        XCTAssertEqual(model.title(at: time), "Working")
        XCTAssertFalse(model.offersStop)
        model.update(stuck(.silent))
        XCTAssertEqual(model.title(at: time), "No sign of life for 2:14")
        XCTAssertEqual(model.title(at: time.addingTimeInterval(1)), "No sign of life for 2:15")
        XCTAssertEqual(model.dot, .stuck)
        XCTAssertTrue(model.offersStop)
        model.update(working([]))
        XCTAssertEqual(model.title(at: time), "Working")
        XCTAssertEqual(model.dot, .running)
        XCTAssertFalse(model.offersStop)
    }

    func testTroubleTheCliHandlesHasItsReasonAndNoButton() {
        let model = model(stuck(.network, "No network. Waiting to reconnect"))
        model.stopAndContinue = {}
        XCTAssertEqual(model.title(at: time), "No network. Waiting to reconnect")
        XCTAssertFalse(model.offersStop)
        // A turn that ended has no trouble left, whatever still says so.
        var over = stuck(.silent)
        over.phase = .stopped
        model.update(over)
        XCTAssertEqual(model.title(at: time), "Stopped")
        XCTAssertFalse(model.offersStop)
        // A copy of a chat can't stop it.
        XCTAssertFalse(self.model(stuck(.silent)).offersStop)
    }

    func testALongCallShowsItsNameAndTime() {
        var turn = working([call(1, .running)])
        turn.startedMs = UInt64(time.timeIntervalSince1970 * 1000) - 7_000
        let model = model(turn)
        XCTAssertNil(model.runningCall(at: time.addingTimeInterval(9)))
        let shown = model.runningCall(at: time.addingTimeInterval(75))
        XCTAssertEqual(shown?.title, "Terminal: make")
        XCTAssertEqual(shown?.time, "1:15")
        model.update(working([call(1, .succeeded)]))
        XCTAssertNil(model.runningCall(at: time.addingTimeInterval(75)))
    }

    func testWithoutThinkingTheStageTellsTheLastCalls() {
        let calls = (1...6).map { GallerySample.call($0, .read, "Read", "\($0).rs", result: "\($0) lines") }
        let model = model(working(calls + [call(7, .failed), call(8, .running)]))
        XCTAssertEqual(model.recentCalls.map(\.seq), [4, 5, 6, 7])
        XCTAssertEqual(model.recentCalls.map(\.outcome), ["4 lines", "5 lines", "6 lines", "failed"])
        XCTAssertEqual(model.recentCalls.first?.title, "Read: 4.rs")
    }

    func testTheSidebarShowsAChatThatDoesNotGetOn() {
        XCTAssertEqual(DotState(chat: .running, proposalWaits: false, stuck: true), .stuck)
        XCTAssertEqual(DotState(chat: .needsYou, proposalWaits: false, stuck: true), .needsYou)
        XCTAssertEqual(DotState(chat: .running, proposalWaits: true, stuck: true), .needsYou)
    }

    // MARK: Size and time

    func testARunningTurnIsOpenAndAnEarlierOneIsAPill() {
        XCTAssertTrue(model(working([])).isOpen)
        // With nothing to tell, the summary is one line.
        let earlier = model(GallerySample.activity(.finished, steps: 4, entries: [call(1, .succeeded)], narration: nil))
        XCTAssertFalse(earlier.isOpen)
        XCTAssertEqual(earlier.height(width: 600), TurnPanelModel.pillHeight, accuracy: 1)
        var resized = 0
        earlier.resized = { resized += 1 }
        earlier.toggle()
        XCTAssertFalse(earlier.isOpen, "a summary has nothing to open but its details")
        XCTAssertEqual(resized, 0)
    }

    // MARK: Summary

    /// The agent's sentences are never cut: more of them take more room.
    func testTheSummaryShowsTheWholeSentence() {
        let long = String(repeating: "This sentence is part of a long one. ", count: 12)
        let short = model(GallerySample.activity(.finished, steps: 4, entries: [], narration: "Done."))
        let tall = model(GallerySample.activity(.finished, steps: 4, entries: [], narration: long))
        XCTAssertEqual(short.narration, "Done.")
        XCTAssertGreaterThan(tall.height(width: 500), short.height(width: 500) + 40)
        XCTAssertGreaterThan(tall.height(width: 300), tall.height(width: 500))
    }

    func testTheSummaryListsWhatIsKnown() {
        let facts = TurnSummary.facts(GallerySample.summary(entries: []))
        XCTAssertEqual(facts.map(\.text), [
            "2 files changed", "sync_test.rs", "sync_events.rs", "cargo test sync: passed",
        ])
        XCTAssertEqual(facts[0].added, 17)
        XCTAssertEqual(facts[0].removed, 6)
    }

    /// What isn't known is never summed up or called passed.
    func testTheSummaryClaimsNothingItDoesNotKnow() {
        var activity = GallerySample.activity(.finished, steps: 3, entries: [], narration: nil)
        activity.changes = [
            FileChange(path: "a.rs", added: 1, removed: 1), FileChange(path: "b.rs", added: nil, removed: nil),
        ]
        activity.checks = [CheckResult(command: "make test", passed: nil), CheckResult(command: "make lint", passed: false)]
        activity.alerts = ["1 command with a warning failed: Deletes files"]
        let facts = TurnSummary.facts(activity)
        XCTAssertEqual(facts.map(\.text), [
            "2 files changed", "a.rs", "b.rs", "make lint: failed", "make test: ran, result not known",
            "1 command with a warning failed: Deletes files", "Not done: Summarize",
        ])
        XCTAssertNil(facts[0].added)
        XCTAssertNil(facts[2].added)
    }

    func testTheSummaryStaysShortAndSaysHowMuchMore() {
        var activity = GallerySample.activity(.finished, steps: 4, entries: [], narration: nil)
        activity.changes = (1...20).map { FileChange(path: "f\($0).rs", added: 1, removed: 0) }
        activity.files = 25
        let facts = TurnSummary.facts(activity)
        XCTAssertEqual(facts.map(\.text), ["25 files changed", "f1.rs", "f2.rs", "f3.rs", "and 22 more"])
        XCTAssertNil(facts[0].added, "five files aren't listed")
    }

    // MARK: Height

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
        XCTAssertEqual(resized, 1)
        model.update(GallerySample.activity(.finished, entries: [], narration: "Done."))
        XCTAssertEqual(resized, 2, "the summary has its own")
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
            let title = model(GallerySample.activity(phase, entries: [], narration: nil)).title(at: time)
            XCTAssertEqual(title == "Waiting for you", phase == .waiting, title)
        }
    }

    /// Finding 5: the compact card fills the width, and its button stays at
    /// the trailing edge, whatever the sentence.
    func testThePillFillsTheWidthWhateverItSays() throws {
        for narration in [nil, "Go.", String(repeating: "A long sentence. ", count: 20)] {
            let model = model(GallerySample.activity(
                .working, entries: [call(1, .succeeded)], narration: narration))
            model.toggle()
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
        var activity = working([])
        activity.first = 50
        rows[0].activity = activity
        h.apply([.reset(rows: rows, total: 120, newer: 0, live: TranscriptLive(state: .running), streaming: nil)])
        let panel = try XCTUnwrap(h.controller.panels[50])
        panel.toggle()
        rows[1].activity = activity
        h.apply([.trimFront(count: 1), .update(rows: [rows[1]])])
        XCTAssertTrue(h.controller.panels[50] === panel)
        XCTAssertFalse(panel.isOpen)
        let compact = h.table.rect(ofRow: 0).height
        panel.toggle()
        h.layout()
        XCTAssertGreaterThan(h.table.rect(ofRow: 0).height, compact)
    }

    // MARK: Place

    /// The turn's rows with the panel below `below`; the rows up to it are
    /// details, the rest shows.
    private func work(_ seqs: ClosedRange<UInt64>, below: UInt64, _ phase: TurnPhase = .working) -> [TranscriptRow] {
        var activity = GallerySample.activity(phase, entries: [call(seqs.lowerBound + 1, .succeeded)], narration: nil)
        activity.first = seqs.lowerBound
        activity.below = below
        return seqs.map { seq in
            if seq == seqs.lowerBound {
                return TranscriptRow(
                    seq: seq, item: .user(text: "Go", accepted: true, attachments: []), activity: activity)
            }
            var row = tool(seq, outputLines: 3)
            row.details = seq <= below
            row.grouped = row.details
            return seq <= below ? row : message(seq)
        }
    }

    private func reset(_ rows: [TranscriptRow], state: ChatState = .running) -> TranscriptPatch {
        .reset(rows: rows, total: rows.last?.seq ?? 0, newer: 0, live: TranscriptLive(state: state), streaming: nil)
    }

    private func panelView(_ h: TranscriptHarness, row: Int) -> NSView? {
        h.table.view(atColumn: 0, row: row, makeIfNecessary: true)?.subviews.first { $0 is NSHostingView<TurnPanel> }
    }

    func testThePanelMovesDownWithTheWorkAndKeepsItsView() throws {
        let h = TranscriptHarness(height: 900)
        h.apply([reset(work(1...4, below: 4))])
        XCTAssertEqual(h.controller.row(ofPanel: 1), 3)
        let panel = try XCTUnwrap(h.controller.panels[1])
        let view = try XCTUnwrap(panelView(h, row: 3))
        XCTAssertEqual(h.table.rect(ofRow: 1).height, 0, accuracy: 0.01)
        let end = h.table.rect(ofRow: 3).maxY

        let next = work(1...6, below: 6)
        h.apply([.append(rows: Array(next[4...])), .update(rows: [next[0]])])
        XCTAssertTrue(h.controller.panels[1] === panel)
        XCTAssertTrue(panelView(h, row: 5) === view, "the same view, one row on")
        XCTAssertNil(panelView(h, row: 3))
        XCTAssertEqual(h.table.rect(ofRow: 3).height, 0, accuracy: 0.01)
        XCTAssertEqual(h.table.rect(ofRow: 5).maxY, end, accuracy: 0.1, "it stays where it was")
    }

    /// The row views are where the table has the rows as soon as the panel
    /// moved on. The table animates new heights where there are layers, as in
    /// the app's windows, and rows it was still moving stayed too low.
    func testRowViewsFollowThePanelAtOnce() {
        let h = TranscriptHarness(height: 900, motion: .animated)
        h.controller.scrollView.wantsLayer = true
        h.window.orderBack(nil)
        defer { h.window.orderOut(nil) }
        func check(_ when: String) {
            h.table.enumerateAvailableRowViews { view, row in
                let rect = h.table.rect(ofRow: row)
                XCTAssertEqual(view.frame.minY, rect.minY, accuracy: 0.5, "row \(row) \(when)")
                XCTAssertEqual(view.frame.height, rect.height, accuracy: 0.5, "row \(row) \(when)")
            }
        }
        h.apply([reset(work(1...2, below: 2))])
        for last in UInt64(3)...8 {
            let rows = work(1...last, below: last)
            h.apply([.append(rows: [rows[rows.count - 1]]), .update(rows: [rows[0]]), .counts(total: last, newer: 0)])
            check("with \(last) rows")
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            check("with \(last) rows, a moment later")
        }
    }

    func testAPanelThatWasOffScreenGetsANewView() throws {
        let h = TranscriptHarness(height: 900)
        h.apply([reset(work(1...4, below: 4))])
        let view = try XCTUnwrap(panelView(h, row: 3))
        // As scrolling away does with a row.
        view.removeFromSuperview()
        Thread.sleep(forTimeInterval: 0.15)
        h.table.reloadData()
        h.layout()
        let next = try XCTUnwrap(panelView(h, row: 3))
        XCTAssertFalse(next === view, "it would play what it missed")
    }

    func testARowBelowThePanelShows() {
        let h = TranscriptHarness(height: 900)
        h.apply([reset(work(1...6, below: 5, .finished), state: .finished)])
        XCTAssertEqual(h.controller.row(ofPanel: 1), 4)
        XCTAssertGreaterThan(h.table.rect(ofRow: 5).height, 10)
    }

    func testDetailsOpenAboveThePanelAndCloseAgain() throws {
        let h = TranscriptHarness()
        h.apply([reset(messages(1...30) + work(31...50, below: 48, .finished) + messages(51...80), state: .finished)])
        h.userScroll(toTop: h.table.rect(ofRow: 47).minY - 150)
        XCTAssertFalse(h.controller.state.isFollowing)
        let panel = try XCTUnwrap(h.controller.panels[31])
        XCTAssertTrue(panel.hasDetails)
        func end() -> CGFloat { h.table.rect(ofRow: 47).maxY - h.viewport.minY }
        let before = end()
        panel.toggleDetails()
        h.layout()
        XCTAssertTrue(panel.detailsOpen)
        XCTAssertGreaterThan(h.table.rect(ofRow: 35).height, 10)
        XCTAssertEqual(end(), before, accuracy: 0.5, "the panel stays under the pointer")
        // They stay open when the window moves.
        h.apply([reset(messages(1...30) + work(31...50, below: 48, .finished) + messages(51...80), state: .finished)])
        XCTAssertGreaterThan(h.table.rect(ofRow: 35).height, 10)
        XCTAssertEqual(h.controller.panels[31]?.detailsOpen, true)
        h.controller.panels[31]?.toggleDetails()
        h.layout()
        XCTAssertEqual(h.table.rect(ofRow: 35).height, 0, accuracy: 0.01)
    }

    /// activity-panel.md, "Details": the box is below a long answer, the
    /// details are above it.
    func testDetailsThatOpenOutOfSightAreScrolledTo() throws {
        let h = TranscriptHarness()
        var turn = work(1...6, below: 8, .finished)
        turn.append(message(7, lines: 120))
        // A memory saved after the answer is right above the box.
        var memory = tool(8, outputLines: 1)
        memory.details = true
        turn.append(memory)
        h.apply([reset(turn, state: .finished)])
        XCTAssertTrue(h.controller.state.isFollowing)
        h.controller.toggleDetails(1)
        h.layout()
        XCTAssertEqual(h.table.rect(ofRow: 1).minY, h.viewport.minY, accuracy: 1, "the first one is at the top")
        XCTAssertFalse(h.controller.state.isFollowing)
        // Closing them moves nothing but them.
        h.controller.toggleDetails(1)
        h.layout()
        XCTAssertEqual(h.table.rect(ofRow: 1).height, 0, accuracy: 0.01)
    }

    func testDetailsOfOneTurnLeaveTheOthersClosed() {
        let h = TranscriptHarness(height: 900)
        h.apply([reset(work(1...6, below: 5, .finished) + work(7...12, below: 11, .finished), state: .finished)])
        h.controller.toggleDetails(7)
        h.layout()
        XCTAssertEqual(h.table.rect(ofRow: 2).height, 0, accuracy: 0.01)
        XCTAssertGreaterThan(h.table.rect(ofRow: 8).height, 10)
    }

    /// chat.md, "Review with fresh eyes": only the last answer's box has the button.
    func testOnlyTheLastAnswersBoxOffersAReview() {
        let h = TranscriptHarness(height: 900)
        h.apply([reset(work(1...6, below: 5, .finished) + work(7...12, below: 11, .finished), state: .finished)])
        XCTAssertNil(h.controller.panels[7]?.reviewOffer)
        func offer(_ blocked: String?) {
            var live = TranscriptLive(state: .finished)
            live.reviewOffer = ReviewOffer(blocked: blocked)
            h.apply([.live(live: live)])
        }
        offer(nil)
        XCTAssertNil(h.controller.panels[1]?.reviewOffer)
        XCTAssertEqual(h.controller.panels[7]?.reviewOffer, ReviewOffer(blocked: nil))
        offer("Not now")
        XCTAssertEqual(h.controller.panels[7]?.reviewOffer?.blocked, "Not now")
        h.apply([.live(live: TranscriptLive(state: .running))])
        XCTAssertNil(h.controller.panels[7]?.reviewOffer)
    }

    /// chat.md, "Suggested next messages": into the message box, never sent,
    /// and never over what the user wrote.
    func testASuggestedMessageOnlyFillsAnEmptyMessageBox() {
        let draft = Draft(.chat(id: "c"))
        draft.take(suggestion: "Run the tests")
        XCTAssertEqual(draft.text, "Run the tests")
        XCTAssertEqual(draft.focusAsked, 1)
        XCTAssertFalse(draft.sending)
        draft.take(suggestion: "Something else")
        XCTAssertEqual(draft.text, "Run the tests")
        XCTAssertEqual(draft.focusAsked, 1)
    }

    /// Opening a chat with a card that waits: the card is there before the
    /// chat's rows are.
    func testACardBeforeTheFirstRowsIsARow() {
        let controller = TranscriptListController(request: { _ in })
        controller.setFooter(AnyView(Color.red.frame(height: 80)), cards: 1)
        XCTAssertEqual(controller.tableView.numberOfRows, 1)
        controller.apply([reset(messages(1...3), state: .needsYou)])
        XCTAssertEqual(controller.tableView.numberOfRows, 4)
        controller.setFooter(nil, cards: 0)
        XCTAssertEqual(controller.tableView.numberOfRows, 3)

        let gone = TranscriptListController(request: { _ in })
        gone.setFooter(AnyView(Color.red.frame(height: 80)), cards: 1)
        gone.setFooter(nil, cards: 0)
        XCTAssertEqual(gone.tableView.numberOfRows, 0)
    }

    /// The panel's row isn't loaded: nothing to draw, nothing to crash on.
    func testAPanelOutsideTheWindowIsNotDrawn() {
        let h = TranscriptHarness()
        h.apply([reset(work(1...4, below: 9))])
        XCTAssertNil(h.controller.row(ofPanel: 1))
        h.controller.toggleDetails(1)
        h.layout()
        XCTAssertGreaterThan(h.table.rect(ofRow: 2).height, 10)
    }

    // MARK: Cards that need the user

    private func question(_ seq: UInt64, actionable: Bool = true) -> TranscriptRow {
        TranscriptRow(seq: seq, item: .questions(
            request: "q\(seq)",
            questions: [QuestionView(id: "q", prompt: "Which?", options: [], multiple: false, freeText: true)],
            answered: !actionable, actionable: actionable), details: !actionable)
    }

    private func card(_ h: TranscriptHarness, _ row: Int) -> (CardContent, CardInputs)? {
        guard case .card(let content, let inputs)? = h.controller.layout(ofRow: row).parts.first else { return nil }
        return (content, inputs)
    }

    func testWaitingCardsAreCounted() throws {
        let h = TranscriptHarness(height: 900)
        var rows = work(1...3, below: 3, .waiting) + [question(4)]
        h.apply([reset(rows)])
        XCTAssertNil(try XCTUnwrap(card(h, 3)).0.count?(), "the only one")
        let inputs = try XCTUnwrap(card(h, 3)).1
        inputs.typed["q"] = "Draft"

        h.apply([.append(rows: [question(5)])])
        XCTAssertEqual(card(h, 3)?.0.count?(), "1 of 2")
        h.controller.setFooter(AnyView(Color.red.frame(height: 120)), cards: 1)
        XCTAssertEqual(card(h, 3)?.0.count?(), "1 of 3")
        XCTAssertEqual(card(h, 4)?.0.count?(), "2 of 3")
        XCTAssertEqual(h.controller.waiting.count(of: .below(0)), "3 of 3")
        XCTAssertEqual(card(h, 3)?.1.typed["q"], "Draft", "counting keeps what was typed")

        // Answered: it goes into the details, and the others count without it.
        rows = work(1...4, below: 4, .waiting)
        h.apply([.update(rows: [rows[0], question(4, actionable: false)])])
        XCTAssertEqual(h.controller.row(ofPanel: 1), 3)
        XCTAssertEqual(h.controller.waiting.count(of: .below(0)), "2 of 2")
        h.controller.setFooter(nil, cards: 0)
        XCTAssertNil(card(h, 4)?.0.count?())
    }

    func testCardsBelowTheTranscriptAreItsLastRow() throws {
        let h = TranscriptHarness()
        h.window.orderBack(nil)
        h.apply([reset(messages(1...40), state: .finished)])
        h.controller.setFooter(AnyView(Color.red.frame(height: 80)), cards: 1)
        XCTAssertEqual(h.controller.footerHeight, 80)
        // It grows by itself, such as with an error under a button.
        h.controller.setFooter(AnyView(Color.red.frame(height: 120)), cards: 1)
        for _ in 0..<50 where h.controller.footerHeight == 80 {
            h.window.displayIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        h.layout()
        XCTAssertEqual(h.controller.footerHeight, 120)
        XCTAssertEqual(h.table.numberOfRows, 41)
        XCTAssertTrue(h.lastRowFullyVisible, "following keeps them in view")
        // Text that streams goes above them.
        h.apply([.stream(change: .start(streaming: Streaming(committed: [], tail: parseMarkdown(text: "Writing").blocks)))])
        XCTAssertEqual(h.table.numberOfRows, 42)
        XCTAssertEqual(h.table.rect(ofRow: 41).height, 120, accuracy: 0.5)
        h.apply([.append(rows: [message(41)])])
        XCTAssertEqual(h.table.rect(ofRow: h.table.numberOfRows - 1).height, 120, accuracy: 0.5)
        h.controller.setFooter(nil, cards: 0)
        h.layout()
        XCTAssertEqual(h.table.numberOfRows, h.controller.window.rows.count + (h.controller.window.streaming == nil ? 0 : 1))
        XCTAssertTrue(h.controller.state.isFollowing)
    }

    func testCardsComingDoNotMoveTheTextBeingRead() {
        let h = TranscriptHarness()
        h.apply([reset(messages(1...40), state: .finished)])
        h.userScroll(toTop: 200)
        let before = h.position(of: 5)
        h.controller.setFooter(AnyView(Color.red.frame(height: 120)), cards: 1)
        h.layout()
        XCTAssertEqual(h.position(of: 5), before)
        XCTAssertFalse(h.controller.state.isFollowing)
    }

    // MARK: Proposals

    private func proposal(
        _ answer: ProposalAnswer, mayRepeat: Bool = false, turnedDown: Bool = false, refused: Bool = false
    ) -> RowLayout {
        TranscriptLayouts.proposalLine(
            ProposalLineView(id: "p", revision: 2, answer: answer, mayRepeat: mayRepeat, changes: [
                ProposalChangeView(label: "Language", before: "English", after: "German", warning: nil, connect: nil),
            ], turnedDown: turnedDown, refused: refused), actions: actions, expanded: false, toggle: {})
    }

    private var allowed: [String] = []
    private var actions: TranscriptActions {
        var actions = TranscriptActions()
        actions.allowProposalAgain = { [unowned self] in allowed.append("\($0) \($1)") }
        return actions
    }

    func testADecidedProposalKeepsItsAnswerAndANoCanBeTakenBack() throws {
        XCTAssertEqual(proposal(.approved).fields.first?.text.string, "You accepted: Language")
        let declined = proposal(.rejected, turnedDown: true)
        XCTAssertEqual(declined.fields.first?.text.string, "You declined: Language")
        guard case .buttons(let buttons)? = declined.parts.last else { return XCTFail("no button") }
        buttons[0].action()
        XCTAssertEqual(allowed, ["p 2"])
        let allowedAgain = proposal(.rejected, mayRepeat: true, turnedDown: true)
        XCTAssertEqual(allowedAgain.parts.count, 2)
        guard case .text? = allowedAgain.parts.last else { return XCTFail("asked for already") }
        // The agent proposed it again since.
        XCTAssertEqual(proposal(.rejected, mayRepeat: true).parts.count, 1)
        // A server in it was declined, and a call that was refused.
        for (layout, line) in [
            (proposal(.approved, turnedDown: true), "You declined a part: Language"),
            (proposal(.rejected, turnedDown: true, refused: true), "You rejected this earlier in this chat: Language"),
        ] {
            XCTAssertEqual(layout.fields.first?.text.string, line)
            guard case .buttons? = layout.parts.last else { return XCTFail("no button") }
        }
    }

    func testAnOpenProposalMarksTheChat() {
        for (state, waits, dot) in [
            (ChatState.seen, true, DotState.needsYou), (.running, true, .needsYou), (.seen, false, .seen),
        ] {
            XCTAssertEqual(DotState(chat: state, proposalWaits: waits), dot)
        }
    }

    func testAnOrdinaryTailStaysAsItIs() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(51...200), total: 200, newer: 0, live: TranscriptLive(state: .seen), streaming: nil)])
        XCTAssertTrue(h.requests.isEmpty)
    }
}
