import AitvarasCore
import AitvarasTokens
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// A short chat drawn by the transcript's own row views.
@MainActor
final class TranscriptSnapshotTests: XCTestCase {
    private static let answer = """
        The test waits for a fixed 200 ms before checking the merged log. On a slow machine the merge sometimes \
        takes longer, so the assertion runs too early.

        ### What I changed

        - The test now waits for the `merged` event instead of sleeping.
        - A 5 s timeout fails the test with a clear message.

        ```swift
        await sync.until(.merged, timeout: .seconds(5))
        #expect(log.entries.count == 3)
        ```

        | Run | Before | After |
        |---|---|---|
        | Local | passed | passed |
        | CI, 20 runs | 3 failed | all passed |

        Nothing is committed yet. See the [test file](https://example.org/test) for the full change.
        """

    func testMessagesLookAsBefore() throws {
        let items: [TranscriptItem] = [
            .user(text: "Can you find out why the sync test fails on CI only?", accepted: true, attachments: []),
            .assistant(answer: parseMarkdown(text: Self.answer), commentary: false),
            .user(
                text: "Good. Please check the other tests for the same mistake, and tell me which of them wait for a fixed time before you change anything.",
                accepted: true, attachments: []),
        ]
        for width in [760, 420] as [CGFloat] {
            for dark in [false, true] {
                try Snapshots.check(
                    TranscriptSample(items: items, width: width)
                        .padding(.vertical, AitvarasTokens.Space.sm)
                        .background(AitvarasTokens.Color.Surface.content),
                    name: "messages-\(Int(width))", width: width, dark: dark)
            }
        }
    }
}
