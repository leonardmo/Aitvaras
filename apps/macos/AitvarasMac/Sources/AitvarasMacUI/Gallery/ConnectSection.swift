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

    /// Each server that isn't connected yet can still be declined.
    private static let unfinished = ProposalView(
        id: "p", revision: 1, status: "approved", mayRepeat: false, changes: [], fields: [],
        servers: [
            ProposalServerView(
                id: "a", name: "Files", status: "ready",
                tools: [ToolMarkView(tool: "read_file", mark: .read), ToolMarkView(tool: "write_file", mark: .change)],
                hosted: false, needsSignIn: false, keys: [], otherKeys: [], hasKey: false, problem: nil),
            ProposalServerView(
                id: "b", name: "Tracker", status: "failed", tools: [], hosted: true, needsSignIn: false,
                keys: ["Authorization"], otherKeys: [], hasKey: false, problem: nil),
        ])

    var body: some View {
        VStack(spacing: 14) {
            ListedServersCard(servers: ["tracker", "local-files"], answer: { _ in })
            ForEach(Array(Self.steps.enumerated()), id: \.offset) { index, step in
                ConnectCard(
                    name: "Tracker", address: "https://mcp.example.com/mcp", place: "Website, on all your devices",
                    headers: index == 0 ? ["X-Region: eu"] : [], step: step, device: "Home server", actions: ConnectActions(decline: .init(title: "Not Now") {}))
            }
            ConfigurationProposalCard(proposal: Self.unfinished, target: nil, kept: nil)
        }
    }
}
