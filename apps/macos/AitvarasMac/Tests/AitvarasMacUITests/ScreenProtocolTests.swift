import AitvarasCore
import Testing

/// The Swift side of the screen protocol: applying patches gives the list
/// the core describes, and the change summary drives minimal table updates.
@MainActor
struct ScreenProtocolTests {
    @Test func keyedListAppliesEditsInOrder() {
        let list = KeyedList<ProjectsPatch>()
        #expect(!list.hasLoaded)
        list.apply([.reset(rows: [ProjectRow(id: "a", name: "A", isGeneral: false, folder: nil, mode: .auto, storage: nil, runsOn: nil, mirrors: nil), ProjectRow(id: "c", name: "C", isGeneral: false, folder: nil, mode: .auto, storage: nil, runsOn: nil, mirrors: nil)])])
        list.apply([
            .insert(index: 1, row: ProjectRow(id: "b", name: "B", isGeneral: false, folder: nil, mode: .auto, storage: nil, runsOn: nil, mirrors: nil)),
            .update(index: 2, row: ProjectRow(id: "c", name: "C2", isGeneral: false, folder: nil, mode: .auto, storage: nil, runsOn: nil, mirrors: nil)),
            .remove(index: 0),
        ])
        #expect(list.rows.map(\.name) == ["B", "C2"])
        #expect(list.hasLoaded)
        #expect(!list.outOfSync)
    }

    @Test func aPatchThatDoesNotFitIsFlaggedNotFatal() {
        let list = KeyedList<ProjectsPatch>()
        list.apply([.reset(rows: [ProjectRow(id: "a", name: "A", isGeneral: false, folder: nil, mode: .auto, storage: nil, runsOn: nil, mirrors: nil)])])
        list.apply([.remove(index: 5), .update(index: 9, row: ProjectRow(id: "x", name: "X", isGeneral: false, folder: nil, mode: .auto, storage: nil, runsOn: nil, mirrors: nil))])
        #expect(list.rows.map(\.id) == ["a"])
        #expect(list.outOfSync)
        list.apply([.reset(rows: [])])
        #expect(!list.outOfSync)
    }

    @Test func windowChangesNetOutWithinABatch() {
        var window = ActivityWindow()
        #expect(window.apply([.reset(rows: rows(1...10), total: 10, newer: 0)]).reset)

        let tail = window.apply([.append(rows: rows(11...13)), .trimFront(count: 3), .counts(total: 13, newer: 0)])
        #expect(tail == ActivityWindow.Change(removedFront: 3, appended: 3))
        #expect(window.rows.map(\.seq) == Array(4...13))

        // Rows prepended and trimmed again in one batch never reach a table.
        let net = window.apply([.prepend(rows: rows(2...3)), .trimFront(count: 3)])
        #expect(net == ActivityWindow.Change(removedFront: 1))
        #expect(window.rows.first?.seq == 5)

        let counts = window.apply([.counts(total: 20, newer: 7)])
        #expect(!counts.touchesRows)
        #expect(window.newer == 7)
        #expect(!window.reachesEnd)
    }

    @Test func indexFindsStableIDs() {
        var window = ActivityWindow()
        window.apply([.reset(rows: rows(100...199), total: 500, newer: 301)])
        #expect(window.index(of: 100) == 0)
        #expect(window.index(of: 150) == 50)
        #expect(window.index(of: 199) == 99)
        #expect(window.index(of: 99) == nil)
        #expect(window.index(of: 200) == nil)
    }

    @Test func retentionGapsLeaveStableAnchorsAndWindowEdges() {
        var window = ActivityWindow()
        window.apply([.reset(rows: rows(5...5) + rows(8...9), total: 4, newer: 1)])
        #expect(window.reachesStart)
        #expect(!window.reachesEnd)
        #expect(window.index(of: 8) == 1)
        #expect(window.index(of: 6) == nil)
        window.apply([.trimFront(count: 1)])
        #expect(!window.reachesStart)
    }

    @Test func oversizedTrimsAreClamped() {
        var window = ActivityWindow()
        window.apply([.reset(rows: rows(1...3), total: 3, newer: 0)])
        window.apply([.trimFront(count: 10)])
        #expect(window.rows.isEmpty)
    }

    @Test func transcriptRowsChangeInPlaceBySeq() {
        var window = TranscriptWindow()
        let live = TranscriptLive(state: .running)
        window.apply([.reset(rows: messages(1...5), total: 5, newer: 0, live: live, streaming: nil)])
        let change = window.apply([
            .trimFront(count: 2), .update(rows: [message(4, lines: 3), message(99)]),
            .append(rows: messages(6...6)),
        ])
        #expect(window.rows.map(\.seq) == [3, 4, 5, 6])
        #expect(window.rows[1] == message(4, lines: 3))
        // Rows outside the window are ignored, not fatal.
        #expect(change.updated == [4])
        #expect(change.removedFront == 2 && change.appended == 1)
    }

    @Test func streamingShowsOnlyAtTheEnd() {
        var window = TranscriptWindow()
        let stream = MarkdownStream()
        guard case .start(let first) = stream.update(text: "Hel") else {
            Issue.record("a stream starts with everything")
            return
        }
        window.apply([.reset(
            rows: messages(1...3), total: 3, newer: 0,
            live: TranscriptLive(state: .running), streaming: first)])
        #expect(window.streaming?.tail == parseMarkdown(text: "Hel").blocks)
        let change = window.apply([.counts(total: 3, newer: 0), .stream(change: stream.update(text: "Hello\n\nWorld\n"))])
        #expect(change.streamChanged && !change.touchesRows)
        #expect(window.streaming.map { $0.committed + $0.tail } == parseMarkdown(text: "Hello\n\nWorld").blocks)
        #expect(window.streaming?.committed.count == 1)
        let ended = window.apply([.stream(change: .end)])
        #expect(ended.streamEnded && window.stream == nil)
        window.apply([.stream(change: stream.update(text: "Next\n\nanswer"))])
        // Scrolled back to an older window: the text isn't after these rows.
        window.apply([.counts(total: 40, newer: 37)])
        #expect(window.streaming == nil)
    }
}
