import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// Messages that can't reach their chat any more (pages.md, "Activity").
/// They stay until the user deletes them.
struct UndeliveredList: View {
    let rows: [UndeliveredRow]
    let delete: (String) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                GroupTitle("Not delivered")
                ForEach(rows, id: \.id) { UndeliveredLine(row: $0, delete: delete) }
            }
            .frame(maxWidth: Appearance.shared.chatSize * AitvarasTokens.ChatRatio.columnWidth)
            .padding(AitvarasTokens.Space.lg)
            .frame(maxWidth: .infinity)
        }
        .frame(maxHeight: Appearance.shared.chatSize * AitvarasTokens.ChatRatio.columnWidth / 3)
        .fixedSize(horizontal: false, vertical: true)
    }
}

private struct UndeliveredLine: View {
    let row: UndeliveredRow
    let delete: (String) -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.md) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                Text(verbatim: row.title).lineLimit(3).textSelection(.enabled)
                Text(verbatim: row.line)
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if !row.text.isEmpty {
                Button("Copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(row.text, forType: .string)
                }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
            }
            Button("Delete") { delete(row.id) }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

extension UndeliveredRow {
    private var fileCount: String? { files == 0 ? nil : files == 1 ? "1 file" : "\(files) files" }

    /// What the user wrote, and how many files go with it.
    var title: String { [text.isEmpty ? nil : text, fileCount].compactMap { $0 }.joined(separator: "\n") }
}

/// The core's list, on the main actor.
final class UndeliveredFeed: UndeliveredListener {
    private let take: @MainActor @Sendable ([UndeliveredRow]) -> Void

    init(_ take: @escaping @MainActor @Sendable ([UndeliveredRow]) -> Void) { self.take = take }

    func onUndelivered(messages: [UndeliveredRow]) {
        let take = take
        Task { @MainActor in take(messages) }
    }
}

extension AppSession {
    func deleteUndelivered(_ id: String) {
        Task {
            do { try await core.deleteUndelivered(id: id) } catch { lastError = Self.describe(error) }
        }
    }
}
