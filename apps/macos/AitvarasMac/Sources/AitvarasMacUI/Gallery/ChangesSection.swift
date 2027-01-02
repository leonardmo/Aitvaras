import AitvarasCore
import AitvarasTokens
import SwiftUI

/// A chat's Changes view, its bars and its pull request form.
struct ChangesSection: View {
    private let files = [
        ChangedFileRow(path: "README.md", change: .modified, from: nil, staged: false),
        ChangedFileRow(path: "plans/water.txt", change: .untracked, from: nil, staged: false),
        ChangedFileRow(path: "beds.md", change: .renamed, from: "garden.md", staged: false),
        ChangedFileRow(path: "old.txt", change: .deleted, from: nil, staged: false),
        ChangedFileRow(path: "schedule.toml", change: .conflicted, from: nil, staged: false),
    ]
    private let diff = DiffRow.parse("""
        @@ -1,4 +1,5 @@
         # Garden planner
         
         Plans the beds.
        -Waters on Mondays.
        +Waters on Mondays
        +and Thursdays.
        """)

    var body: some View {
        sample("Files and the picked one's diff") {
            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(files, id: \.path) { file in
                        ChangeFileLine(file: file, selected: file.path == "README.md") {}
                    }
                    Spacer(minLength: 0)
                }
                .padding(AitvarasTokens.Space.sm)
                .frame(width: 220)
                AitvarasTokens.Color.Line.separator.frame(width: 1)
                DiffView(path: "README.md", rows: diff)
            }
            .frame(width: 640, height: 220)
            .background(AitvarasTokens.Color.Surface.content)
        }
        sample("When git and the chat disagree") {
            VStack(spacing: 0) {
                GitBar(text: "This chat's worktree is gone. Its branch aitvaras/chat-7f3a is still there.") {
                    Button("Recreate from Branch") {}.buttonStyle(.aitvaras(.primary))
                }
                GitBar(text: "The folder is on main now, not aitvaras/chat-7f3a.") {
                    Button("Use Git's State") {}.buttonStyle(.aitvaras(.secondary))
                }
            }
            .frame(width: 640)
        }
        sample("A pull request, checked before its card") {
            PullRequestForm(
                draft: PullRequestDraft(
                    title: "Water on Thursdays too", description: "Adds Thursday to the schedule.", base: "main",
                    head: "aitvaras/chat-7f3a", draft: true),
                cancel: {}, create: { _ in })
            .frame(width: 640)
        }
    }

    private func sample(_ caption: String, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text(caption)
                .font(.system(size: AitvarasTokens.Text.caption))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            content()
        }
    }
}
