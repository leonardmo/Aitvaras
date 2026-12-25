import AitvarasCore
import SwiftUI

/// Connecting a hosted MCP server, step by step on its card.
struct ConnectSection: View {
    private static let steps: [ConnectStep] = [
        .ask, .connecting,
        .open(host: "auth.example.com", url: "https://auth.example.com"),
        .signIn(again: true), .keys(["Authorization"]),
        .failed("the sign-in was cancelled"), .elsewhere,
        .connected(["search_issues", "read_issue", "create_issue"]),
    ]

    var body: some View {
        VStack(spacing: 14) {
            ListedServersCard(servers: ["tracker", "local-files"], answer: { _ in })
            ForEach(Self.steps.indices, id: \.self) { index in
                ConnectCard(
                    name: "Tracker", address: "https://mcp.example.com/mcp", place: "Website, on all your devices",
                    headers: index == 0 ? ["X-Region: eu"] : [], step: Self.steps[index], device: "Home server", actions: ConnectActions(cancel: {}))
            }
        }
    }
}
