import AitvarasCore
import SwiftUI

/// The launch window: trying again, and every problem it can show.
struct LaunchSection: View {
    private static let problems: [OpenError] = [
        .UpdateFailed(
            message: "Your data couldn't be updated for this version, so it was restored from the backup."
                + "\n\nduplicate column name: title",
            backups: "/backups"),
        .Failed(message: "Aitvaras can't read its data. Nothing was changed.\n\nfile is not a database"),
        .AlreadyRunning(message: ""),
        .NewerData(
            message: "Your data was last used by a newer version of Aitvaras. Install that version or a later one "
                + "to open it. Nothing was changed."),
    ]

    var body: some View {
        VStack(spacing: 14) {
            LaunchWindowContent.tryingAgain
            ForEach(Array(Self.problems.enumerated()), id: \.offset) { _, problem in
                LaunchWindowContent.problem(LaunchProblem(problem), answer: { _ in })
            }
        }
    }
}
