import AitvarasCore
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class ConnectTests: XCTestCase {
    private func server(
        _ status: String, needsSignIn: Bool = false, keys: [String] = [], tools: [String] = [],
        problem: String? = nil, otherKeys: [String] = [], hasKey: Bool = false
    ) -> ProposalServerView {
        ProposalServerView(
            id: "s", name: "Tracker", status: status, tools: tools.map { ToolMarkView(tool: $0, mark: .read) },
            hosted: true, needsSignIn: needsSignIn, keys: keys, otherKeys: otherKeys, hasKey: hasKey, problem: problem)
    }

    private func signIn(_ status: McpSignInStatus, problem: String? = nil) -> McpSignIn {
        let page = status == .waiting
        return McpSignIn(
            serverId: "s", status: status, host: page ? "auth.example.com" : nil,
            url: page ? "https://auth.example.com/authorize" : nil, problem: problem)
    }

    func testAProposalsServerGoesStepByStep() {
        XCTAssertEqual(ConnectStep(server("waiting"), signIn: nil, here: true), .connecting)
        XCTAssertEqual(
            ConnectStep(server("failed", needsSignIn: true), signIn: signIn(.waiting), here: true),
            .open(host: "auth.example.com", url: "https://auth.example.com/authorize"))
        XCTAssertEqual(
            ConnectStep(server("failed", needsSignIn: true), signIn: signIn(.failed, problem: "Cancelled"), here: true),
            .failed("Cancelled"))
        XCTAssertEqual(ConnectStep(server("failed", keys: ["X-Key"]), signIn: nil, here: true), .keys(["X-Key"]))
        XCTAssertEqual(
            ConnectStep(server("enabled", tools: ["find"]), signIn: signIn(.signedIn), here: true),
            .connected([ToolMarkView(tool: "find", mark: .read)]))
    }

    /// Another device's sign-in never opens a page on this Mac.
    func testAnotherDevicesSignInStaysThere() {
        XCTAssertEqual(
            ConnectStep(server("failed", needsSignIn: true), signIn: signIn(.waiting), here: false), .elsewhere)
        // It couldn't start there: its state is on that device, so the card says why.
        let failed = server("failed", needsSignIn: true, problem: "No answer.")
        XCTAssertEqual(ConnectStep(failed, signIn: nil, here: false), .failed("No answer."))
        // On this Mac the sign-in's own state says it, once.
        XCTAssertEqual(
            ConnectStep(failed, signIn: signIn(.failed, problem: "No answer."), here: true), .failed("No answer."))
    }

    func testOnlyWebPagesOpen() {
        for page in ["https://auth.example.com/a", "http://127.0.0.1:4000/a", "http://localhost/a"] {
            XCTAssertTrue(SettingsModel.mayOpen(URL(string: page)!), page)
        }
        for page in ["http://auth.example.com/a", "file:///etc/hosts", "tracker://sign-in", "http://localhost.example.com"] {
            XCTAssertFalse(SettingsModel.mayOpen(URL(string: page)!), page)
        }
    }

    func testAProjectsListIsCounted() {
        XCTAssertEqual(ListedServersCard.title(1), "This project lists an MCP server")
        XCTAssertEqual(ListedServersCard.title(3), "This project lists 3 MCP servers")
    }

    /// "1 of 3" counts what the user still has to do.
    func testAConnectedServerNoLongerWaits() {
        func proposal(_ status: String, _ server: ProposalServerView?, changes: Int = 1) -> ProposalView {
            let connect = ProposalConnectView(
                name: "Tracker", address: "https://mcp.example.com/mcp", scope: "Website", location: "all your devices",
                headers: [])
            let change = ProposalChangeView(label: "", before: "", after: "", warning: nil, connect: connect)
            return ProposalView(
                id: "p", revision: 1, status: status, mayRepeat: false, changes: Array(repeating: change, count: changes), fields: [],
                servers: server.map { [$0] } ?? [])
        }
        XCTAssertTrue(proposal("pending", nil).waits)
        XCTAssertTrue(proposal("approved", server("failed", needsSignIn: true)).waits)
        XCTAssertFalse(proposal("approved", server("enabled")).waits)
        XCTAssertTrue(proposal("approved", server("failed"), changes: 2).waits)
        XCTAssertFalse(proposal("approved", server("enabled"), changes: 2).waits, "several changes, all done")
        XCTAssertFalse(proposal("rejected", nil).waits, "declined before its server was connected")
        XCTAssertNil(proposal("rejected", nil).connects)
        XCTAssertTrue(GallerySample.proposal.waits)
    }

    func testALongToolListIsCut() {
        let tools = (1...10).map { "tool\($0)" }
        XCTAssertTrue(ConnectSteps.list(tools).hasSuffix("tool8 and 2 more"))
        XCTAssertLessThan(ConnectSteps.list([String(repeating: "x", count: 500)]).count, 50)
    }

    func testManyToolsAreCountedByWhatTheyMayDo() {
        let marks = Array(repeating: ToolMarkKind.read, count: 700) + Array(repeating: .critical, count: 300)
        XCTAssertEqual(ToolCounts.text(marks), "1000 tools: 700 Read, 300 Critical")
        XCTAssertEqual(ToolCounts.text([.change]), "1 tool: 1 Change")
        XCTAssertEqual(ToolCounts.text([]), "It has no tools.")
    }

    /// A card with 1,000 tools is as high as one with 9.
    func testACommandsManyToolsAreFolded() {
        func height(_ count: Int) -> CGFloat {
            var server = server("ready", tools: (0..<count).map { "tool\($0)" })
            server.hosted = false
            let proposal = ProposalView(
                id: "p", revision: 1, status: "approved", mayRepeat: false, changes: [], fields: [], servers: [server])
            let host = NSHostingView(
                rootView: ConfigurationProposalCard(proposal: proposal, target: nil, kept: nil) { nil }.frame(width: 600))
            return host.fittingSize.height
        }
        XCTAssertEqual(height(1000), height(9))
        XCTAssertGreaterThan(height(8), height(1))
    }

    func testTheSignInSaysWhoGetsTheAccess() {
        XCTAssertTrue(ConnectSteps.advice("https://mcp.example.com/mcp").contains("mcp.example.com can use"))
        XCTAssertTrue(ConnectSteps.advice("http://127.0.0.1:4000/mcp").contains("127.0.0.1:4000 can use"))
    }

    func testAFailedCheckSaysWhyOnce() {
        let refused = ConnectStep(server("failed", keys: ["X-Key"], problem: "Refused."), signIn: nil, here: true)
        XCTAssertNotEqual(refused, .keys(["X-Key"]), "a refused key differs from the first empty field")
        XCTAssertEqual(ConnectSteps.message(refused, error: nil, busy: false), "Refused.")
        XCTAssertNil(ConnectSteps.message(.keys(["X-Key"]), error: nil, busy: false))
        // Until the next click, and then the newer reason alone.
        XCTAssertNil(ConnectSteps.message(refused, error: nil, busy: true))
        XCTAssertEqual(ConnectSteps.message(refused, error: "Offline.", busy: false), "Offline.")

        XCTAssertEqual(
            ConnectStep(
                server("failed", problem: "Too slow.", otherKeys: ["X-Key"], hasKey: true), signIn: nil, here: true),
            .failed("Too slow.", keys: ["X-Key"], saved: true))
        XCTAssertEqual(
            ConnectStep(server("failed"), signIn: nil, here: true), .failed("The server didn't answer as expected."),
            "a proposal from before reasons were kept")
    }

    func testACoreErrorShowsItsWordsOnly() {
        XCTAssertEqual(AppSession.describe(CoreError.Invalid(message: "Enter the server's key.")), "Enter the server's key.")
    }

    func testAProblemReadsAsASentence() {
        XCTAssertEqual(ConnectSteps.sentence("the sign-in was cancelled"), "The sign-in was cancelled.")
        XCTAssertEqual(ConnectSteps.sentence("It failed."), "It failed.")
    }

    func testSettingsShowsWhatTheUserHasToDo() {
        func state(
            _ signIn: McpSignIn? = nil, _ connection: McpConnection? = nil, problem: String? = nil
        ) -> HostedState {
            HostedState(signIn: signIn, connection: connection, connecting: false, problem: problem)
        }
        let connected = McpConnection.connected(tools: ["find", "close"].map {
            McpToolRow(tool: $0, mark: .read, changed: false, definition: "1")
        })
        XCTAssertEqual(state(), .untried)
        XCTAssertEqual(state(signIn(.signedIn)), .signedIn)
        XCTAssertEqual(state(signIn(.signedIn), connected), .connected(tools: 2))
        // A sign-in that ended wins over an earlier success.
        XCTAssertEqual(state(signIn(.again), connected), .step(.signIn(again: true)))
        // The failed sign-in only says it has none.
        XCTAssertEqual(state(signIn(.failed), .needsKey(problem: nil)), .step(.keys(["Authorization"])))
        XCTAssertEqual(
            state(nil, .needsKey(problem: "Refused.")), .step(.keys(["Authorization"], problem: "Refused.")))
        XCTAssertEqual(
            state(nil, .failed(problem: "Too slow.", hasKey: true)),
            .step(.failed("Too slow.", keys: ["Authorization"], saved: true)))
        XCTAssertEqual(state(nil, .failed(problem: "Too slow.", hasKey: false)), .step(.failed("Too slow.")))
        XCTAssertEqual(state(problem: "Offline"), .step(.failed("Offline")))
        // A key that couldn't be saved can be typed again at once.
        XCTAssertEqual(
            state(nil, .needsKey(problem: "Refused."), problem: "Not saved."),
            .step(.keys(["Authorization"], problem: "Not saved.")))
        XCTAssertEqual(
            state(nil, .failed(problem: "Too slow.", hasKey: true), problem: "Not saved."),
            .step(.failed("Not saved.", keys: ["Authorization"], saved: true)))
    }
}
