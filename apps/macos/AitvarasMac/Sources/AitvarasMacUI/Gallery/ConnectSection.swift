import AitvarasCore
import SwiftUI

/// Connecting a hosted MCP server, step by step on its card.
struct ConnectSection: View {
    private static let steps: [ConnectStep] = [
        .ask, .connecting,
        .open(host: "auth.example.com", url: "https://auth.example.com"),
        .signIn(again: true), .keys(["Authorization"]),
        .keys(["Authorization"], problem: "The server didn't accept this key."),
        .failed("the sign-in was cancelled"),
        .failed("The server didn't answer in time.", keys: ["Authorization"], saved: true), .elsewhere,
        .connected([
            ToolMarkView(tool: "search_issues", mark: .read), ToolMarkView(tool: "read_issue", mark: .read),
            ToolMarkView(tool: "create_issue", mark: .change),
        ]),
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
