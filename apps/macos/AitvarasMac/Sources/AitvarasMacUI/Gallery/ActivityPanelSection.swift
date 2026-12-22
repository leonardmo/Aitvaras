import AitvarasCore
import AitvarasTokens
import SwiftUI

struct ActivityPanelSection: View {
    /// A run played back, to see the panel move.
    @State private var run: TurnPanelModel?

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            Button("Play a run") { run = TurnPanelModel(GallerySample.run[0].activity) }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
            if let run {
                TurnPanel(model: run)
                    .frame(height: run.height)
                    .id(ObjectIdentifier(run))
                    .task(id: ObjectIdentifier(run)) { await play(run) }
            }
            ForEach(GallerySample.panels.indices, id: \.self) { index in
                let panel = GallerySample.panels[index]
                TurnPanel(model: panel).frame(height: panel.height)
            }
        }
    }

    private func play(_ run: TurnPanelModel) async {
        let began = UInt64(Date().timeIntervalSince1970 * 1000)
        for moment in GallerySample.run {
            try? await Task.sleep(for: .seconds(moment.after))
            if Task.isCancelled { return }
            var activity = moment.activity
            activity.startedMs = began
            if activity.stoppedMs != nil { activity.stoppedMs = UInt64(Date().timeIntervalSince1970 * 1000) }
            run.update(activity)
        }
    }
}

extension GallerySample {
    /// A turn's news, one after the other.
    static var run: [(after: Double, activity: TurnActivity)] {
        let test = "cargo test sync"
        let first = [call(1, .terminal, "Bash", test, .failed, detail: "1 failed")]
        let reads = (2...5).map { call($0, .read, "Read", "sync_\($0).rs") }
        let edit = call(6, .edit, "Edit", "sync_test.rs", detail: "sync.until(.merged)")
        let all = first + reads + [edit]
        let running = call(7, .terminal, "Bash", test, .running)
        let half = call(7, .terminal, "Bash", test, .running, detail: "running 20 tests\n10 passed")
        let passed = call(7, .terminal, "Bash", test, detail: "running 20 tests\n20 passed")
        func news(_ steps: Int, _ entries: [ActivityEntry], _ narration: String, _ thinking: String? = nil) -> TurnActivity {
            activity(.working, steps: steps, entries: entries, narration: narration, thinking: thinking)
        }
        return [
            (0, news(0, [], "Reading the failing sync test.")),
            (1, news(0, [call(1, .terminal, "Bash", test, .running)], "Running the test to see it fail.")),
            (2, news(0, first, "Running the test to see it fail.")),
            (2, news(0, first, "Running the test to see it fail.", "It fails after 200 ms, so a fixed wait is likely.")),
            (2, news(1, first + reads, "Reading where the merge is announced.")),
            (3, news(1, all, "Replacing the fixed wait with the merged event.")),
            (3, news(2, all + [running], "Running the sync test 20 times.")),
            (1.5, news(2, all + [half], "Running the sync test 20 times.")),
            (1.5, news(3, all + [passed], "Running the sync test 20 times.")),
            (3, activity(.finished, steps: 4, entries: all + [passed], narration: "Finished: the test passes every time.")),
        ]
    }

    /// When the sample turns started, and the time their clocks show.
    private static let start: UInt64 = 1_700_000_000_000
    private static let clock: () -> Date = { Date(timeIntervalSince1970: 1_700_000_104) }

    static func call(
        _ seq: UInt64, _ kind: ActivityKind, _ name: String, _ text: String, _ state: ToolRowState = .succeeded,
        detail: String = ""
    ) -> ActivityEntry {
        ActivityEntry(
            seq: seq, at: UInt32(seq * 7), kind: kind, name: name, text: text,
            files: kind == .read || kind == .edit ? [text] : [],
            state: kind == .narration ? nil : state, detail: detail)
    }

    static func activity(
        _ phase: TurnPhase, steps: Int = 2, entries: [ActivityEntry], narration: String?, thinking: String? = nil
    ) -> TurnActivity {
        let plan = ["Read the failing test", "Replace the fixed wait", "Run the test 20 times", "Summarize"]
        return TurnActivity(
            phase: phase, panel: true,
            steps: plan.enumerated().map { index, text in
                ActivityStep(text: text, state: index < steps ? .done : index == steps ? .active : .pending)
            },
            entries: entries, calls: UInt32(entries.filter { $0.kind != .narration }.count), files: 2,
            narration: narration, thinking: thinking, startedMs: start,
            stoppedMs: phase == .working ? nil : start + 104_000, waitedMs: 0)
    }

    @MainActor static var panels: [TurnPanelModel] {
        let entries = [
            call(1, .narration, "", "Reading the failing sync test to see what it waits for."),
            call(2, .read, "Read", "sync_test.rs"), call(3, .search, "Grep", "merged"),
            call(4, .narration, "", "Replacing the fixed wait with the merged event."),
            call(5, .edit, "Edit", "sync_test.rs"), call(6, .terminal, "Bash", "cargo test merge", .failed, detail: "1 failed"),
        ]
        func panel(_ activity: TurnActivity, open: Bool = true) -> TurnPanelModel {
            let model = TurnPanelModel(activity, clock: clock, automatic: false)
            if model.isOpen != open { model.toggle() }
            return model
        }
        let running = call(
            7, .terminal, "Bash", "cargo test sync", .running,
            detail: "running 20 tests\ntest merge_waits_for_event ... ok\ntest merge_times_out_cleanly ... ok")
        let saying = "Running the sync test 20 times to check the fix holds on slow runners."
        let history = panel(activity(.working, entries: entries, narration: saying))
        history.showsHistory = true
        let done = activity(.finished, steps: 4, entries: entries, narration: "Finished: the test waits for the merged event.")
        return [
            panel(activity(.working, entries: entries + [running], narration: saying)),
            panel(activity(
                .working, entries: entries, narration: saying,
                thinking: "Twenty runs in a row should surface the old flake if it is still there.")),
            history,
            panel(done),
            panel(activity(.working, entries: entries, narration: saying), open: false),
            panel(activity(.waiting, entries: entries, narration: saying), open: false),
            panel(done, open: false),
        ]
    }
}
