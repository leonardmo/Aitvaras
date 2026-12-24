import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The one offer to look at the MCP servers a project lists in its own
/// `.mcp.json` (settings-and-proposals.md, "A project's own list"). The file
/// may be anybody's, so Review only puts a card for each server in the chat.
struct ListedServersCard: View {
    let servers: [String]
    var error: String?
    var busy = false
    let answer: (_ review: Bool) -> Void

    static func title(_ count: Int) -> String {
        count == 1 ? "This project lists an MCP server" : "This project lists \(count) MCP servers"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text(Self.title(servers.count))
                .font(.system(size: AitvarasTokens.Text.title3, weight: AitvarasTokens.FontWeight.semibold))
                .accessibilityAddTraits(.isHeader)
            Text(verbatim: ConnectSteps.list(servers))
                .font(.system(size: AitvarasTokens.Text.body))
                .textSelection(.enabled)
            Text("They come from its .mcp.json. Nothing is added or started until you approve it, one by one.")
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            if let error {
                Text(verbatim: error)
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Risk.text)
            }
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer(minLength: 0)
                Button("Not Now") { answer(false) }.buttonStyle(.aitvaras(.secondary))
                Button("Review") { answer(true) }.buttonStyle(.aitvaras(.primary))
            }
            .disabled(busy)
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.vertical, 14)
        .background { CardSurface(tone: .needsYou) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Needs you: \(Self.title(servers.count))")
    }
}

/// Asks the core whether `chat`'s project has an offer. Only for chats on
/// this Mac: the file and its commands are on the device the chat runs on.
struct ListedServersOffer: View {
    let chat: String
    let core: AitvarasCore
    @State private var servers: [String] = []
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        VStack(spacing: 0) {
            if !servers.isEmpty {
                ListedServersCard(servers: servers, error: error, busy: busy, answer: answer)
                    .padding(.horizontal, AitvarasTokens.Space.md)
                    .padding(.top, AitvarasTokens.Space.md)
            }
        }
        .task(id: chat) {
            // A file that can't be read is no offer.
            servers = (try? await core.listedServers(chat: chat)) ?? []
        }
    }

    private func answer(_ review: Bool) {
        busy = true
        error = nil
        Task {
            defer { busy = false }
            do {
                _ = try await core.answerListedServers(chat: chat, review: review)
                servers = []
            } catch {
                self.error = AppSession.describe(error)
            }
        }
    }
}
