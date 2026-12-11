import AitvarasCore
import AitvarasTokens
import SwiftUI

struct ActivityPanelSection: View {
    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            ForEach(GallerySample.panels.indices, id: \.self) { index in
                let panel = GallerySample.panels[index]
                TurnPanel(model: panel).frame(height: panel.height)
            }
        }
    }
}

extension GallerySample {
    /// When the sample turns started, and the time their clocks show.
    private static let start: UInt64 = 1_700_000_000_000
    private static let clock: () -> Date = { Date(timeIntervalSince1970: 1_700_000_104) }

    static func call(
        _ seq: UInt64, _ kind: ActivityKind, _ name: String, _ text: String, _ state: ToolRowState = .succeeded,
        detail: String = ""
    ) -> ActivityEntry {
        ActivityEntry(
            seq: seq, at: UInt32(seq * 7), kind: kind, name: name, text: text,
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
