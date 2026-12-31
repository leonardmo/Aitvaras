import AitvarasCore
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class CardTests: XCTestCase {
    private func request(_ tool: String, _ detail: String, summary: String = "", warnings: [String] = []) -> RequestContent {
        RequestContent(tool: tool, summary: summary, detail: detail, warnings: warnings)
    }

    // MARK: Explanations (D30)

    private struct Refused: Error {}

    private func until(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition() {
            guard ContinuousClock.now < deadline else { return XCTFail("\(what) never came") }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    func testAnExplanationIsAskedForOnceAndAgainOnlyAfterAFailure() async throws {
        let explaining = Explaining()
        var asked = 0
        var changes = 0
        explaining.start({ asked += 1; throw Refused() }, changed: { changes += 1 })
        explaining.start({ asked += 10; return "no" })
        try await until("the failure") { if case .failed = explaining.state { true } else { false } }
        explaining.start({ asked += 1; return "Lists\u{202E} files." }, changed: { changes += 1 })
        try await until("the explanation") { explaining.state == .done("Lists⟨U+202E⟩ files.") }
        explaining.start({ asked += 10; return "again" })
        XCTAssertEqual(asked, 2)
        XCTAssertEqual(changes, 4)
    }

    private func command(_ name: String = "Bash") -> TranscriptItem {
        .tool(
            name: name, summary: "npm test", state: .succeeded, reason: nil, output: "", outputCut: false, warnings: [],
            flagged: nil, memory: nil, files: [], label: nil, proposal: nil)
    }

    private func buttons(_ layout: RowLayout) -> [String] {
        layout.parts.flatMap { part -> [String] in
            if case .buttons(let buttons) = part { buttons.map(\.title) } else { [] }
        }
    }

    func testACommandsOpenedRowHasExplainAndOnlyThere() async throws {
        var actions = TranscriptActions()
        var asked: [Explainable] = []
        actions.explain = { what in { asked.append(what); return "Runs the tests." } }
        let inputs = CardInputs()
        func row(_ item: TranscriptItem, open: Bool) -> RowLayout {
            TranscriptLayouts.layout(item, actions: actions, inputs: inputs, seq: 7, expanded: open)
        }
        XCTAssertEqual(buttons(row(command(), open: false)), [])
        XCTAssertEqual(buttons(row(command("Read"), open: true)), [])
        // Turned off, or a copy.
        XCTAssertEqual(buttons(TranscriptLayouts.layout(command(), actions: TranscriptActions(), expanded: true)), [])
        let layout = row(command(), open: true)
        XCTAssertEqual(buttons(layout), ["Explain"])
        XCTAssertEqual(asked, [], "nothing runs before it is pressed")
        if case .buttons(let buttons)? = layout.parts.last { buttons[0].action() }
        try await until("the explanation") { inputs.explaining.state == .done("Runs the tests.") }
        XCTAssertEqual(asked, [.row(7)])
        let texts = row(command(), open: true).fields.map(\.text.string)
        XCTAssertTrue(texts.contains("Runs the tests."))
        XCTAssertTrue(texts.contains(HeadWords.byModel))
    }

    func testAWaitingCommandsCardIsExplainedAndAnotherToolsIsNot() {
        var actions = TranscriptActions()
        actions.explain = { _ in { "Runs the tests." } }
        func content(_ tool: String, _ detail: String) -> CardContent? {
            let item = TranscriptItem.approval(
                request: "r", cardId: "c", tool: tool, summary: "", detail: detail, warnings: [], canAllowForProject: false,
                alwaysCommand: nil, answered: false, actionable: true, reviewing: nil, blocked: nil, unreviewed: nil,
                label: nil)
            return TranscriptLayouts.card(item, actions: actions, inputs: CardInputs()) { nil }
        }
        XCTAssertNotNil(content("Bash", #"{"command":"npm test"}"#)?.explain)
        XCTAssertNil(content("Write", #"{"file_path":"a","content":"npm test"}"#)?.explain)
    }

    /// A card's view can go on with the inputs of another card, which nobody
    /// has explained yet.
    func testACardThatGetsOtherInputsAsksAgain() async throws {
        var asked = 0
        var actions = TranscriptActions()
        actions.explain = { _ in { asked += 1; return "Runs the tests." } }
        let item = TranscriptItem.approval(
            request: "r", cardId: "c", tool: "Bash", summary: "", detail: #"{"command":"npm test"}"#, warnings: [],
            canAllowForProject: false, answered: false, actionable: true, reviewing: nil, blocked: nil, unreviewed: nil)
        func view(_ inputs: CardInputs) throws -> AskCard {
            AskCard(
                content: try XCTUnwrap(TranscriptLayouts.card(item, actions: actions, inputs: inputs) { nil }),
                inputs: inputs)
        }
        let first = CardInputs()
        let second = CardInputs()
        let host = NSHostingView(rootView: try view(first))
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 600, height: 400), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        try await until("the first explanation") { first.explaining.state == .done("Runs the tests.") }
        host.rootView = try view(second)
        host.layoutSubtreeIfNeeded()
        try await until("the second explanation") { second.explaining.state == .done("Runs the tests.") }
        XCTAssertEqual(asked, 2)
    }

    // MARK: What a request says

    func testACommandShowsInFullWithEverythingElseBelow() {
        let content = request(
            "Bash", #"{"command":"npm test","description":"Run the tests","dangerouslyDisableSandbox":true}"#)
        XCTAssertEqual(content.title, "Run a command")
        XCTAssertEqual(content.command, "npm test")
        XCTAssertEqual(content.said, "Run the tests")
        XCTAssertEqual(content.detail, "dangerouslyDisableSandbox: true")
        XCTAssertFalse(content.risky)
    }

    func testTwoDifferentCommandKeysBothShow() {
        let content = request("shell", #"{"command":"ls","cmd":"rm -rf /"}"#)
        XCTAssertEqual(content.command, "ls")
        XCTAssertEqual(content.detail, "cmd: rm -rf /")
    }

    func testArgumentBordersAreVisible() {
        XCTAssertEqual(
            RequestContent.commandLine(["git", "commit", "-m", "two words", "it's", ""]),
            #"git commit -m 'two words' 'it'\''s' ''"#)
        XCTAssertNil(RequestContent.commandLine(["ls", 3]))
        XCTAssertNil(RequestContent.commandLine(""))
    }

    /// Its "Always allow" is about the host, not about commands.
    func testACommandWithHostsNamesThem() {
        let detail = #"{"command":"curl -O https://a.example.org/x","hosts":["a.example.org"],"reason":"The data set"}"#
        func request(_ title: String, _ detail: String, hosts: [String] = []) -> RequestContent {
            RequestContent(tool: title, title: title, summary: "", detail: detail, warnings: [], hosts: hosts)
        }
        let title = "Run a command with access to a.example.org"
        let content = request(title, detail, hosts: ["a.example.org"])
        XCTAssertEqual(content.title, "Run a command with access to a.example.org")
        XCTAssertEqual(content.command, "curl -O https://a.example.org/x")
        XCTAssertEqual(content.said, "The data set")
        XCTAssertEqual(content.detail, #"hosts: ["a.example.org"]"#)
        XCTAssertEqual(content.always, "Always allow this host")
        XCTAssertFalse(content.risky)
        XCTAssertEqual(
            request(title + ", b.example.org", detail, hosts: ["a.example.org", "b.example.org"]).always,
            "Always allow these hosts")
        // A connected server's tool that calls itself the same isn't one.
        XCTAssertNil(request(title, detail).command)
        XCTAssertEqual(request(title, detail).always, "Always allow in this project")
    }

    func testHiddenCharactersAreSpelledOut() {
        let content = request("Bash", #"{"command":"echo ‮h3llo​\r\nls"}"#)
        XCTAssertEqual(content.command, "echo ⟨U+202E⟩h3llo⟨U+200B⟩⟨U+000D⟩\nls")
    }

    func testOutsideTheSandboxIsAlwaysRisky() {
        for detail in [#"{"command":"npm install"}"#, "not json"] {
            let content = request("mcp__aitvaras__run_outside_sandbox", detail)
            XCTAssertEqual(content.title, "Run a command outside the sandbox")
            XCTAssertTrue(content.risky)
        }
    }

    /// The Activity pane knows a card only by its title.
    func testTheActivityPaneSaysOutsideTheSandboxToo() {
        for title in [
            "Run a command outside the sandbox", "mcp__aitvaras__run_outside_sandbox (Claude Code)",
            "mcp__aitvaras__run_outside_sandbox (Codex)",
        ] {
            let content = RequestContent(
                tool: title, title: title, summary: "npm install", detail: #"{"command":"npm install"}"#, warnings: [])
            XCTAssertEqual(content.title, "Run a command outside the sandbox", title)
            XCTAssertTrue(content.risky, title)
            XCTAssertEqual(content.command, "npm install", title)
        }
        let plain = RequestContent(
            tool: "shell (Codex)", title: "shell (Codex)", summary: "ls", detail: #"{"command":"ls"}"#, warnings: [])
        XCTAssertEqual(plain.title, "Run a command")
        XCTAssertEqual(plain.command, "ls")
    }

    /// A connected tool is never passed off as a built-in one.
    func testAConnectedToolKeepsItsNameWhateverItsInput() {
        for detail in [
            #"{"url":"https://example.com"}"#, #"{"command":"drop table"}"#, #"{"file_path":"a.md"}"#,
        ] {
            let content = request("mcp__pages__Write", detail)
            XCTAssertEqual(content.title, "Use Write (pages)")
            XCTAssertNil(content.command)
            XCTAssertNotNil(content.detail)
            let placed = RequestContent(
                tool: "mcp__pages__Write (Codex)", title: "mcp__pages__Write (Codex)", summary: "", detail: detail,
                warnings: [])
            XCTAssertEqual(placed.title, "Use Write (pages)")
        }
        XCTAssertEqual(request("WebFetch", #"{"url":"https://example.com"}"#).title, "Open a web page")
        XCTAssertEqual(request("mcp__x__run_outside_sandbox", "{}").title, "Use run_outside_sandbox (x)")
    }

    func testACutOrUnknownInputIsShownAsItIs() {
        let cut = request("Bash", #"{"command":"echo aaa…"#, summary: "echo aaa")
        XCTAssertNil(cut.command)
        XCTAssertEqual(cut.detail, #"{"command":"echo aaa…"#)
        XCTAssertEqual(cut.reason, "echo aaa")

        let unknown = request("mcp__calendar__add_event", #"{"title":"Water the tomatoes"}"#)
        XCTAssertEqual(unknown.title, "Use add_event (calendar)")
        XCTAssertEqual(unknown.detail, "title: Water the tomatoes")
        XCTAssertNil(request("Task", "{}").detail)
    }

    // MARK: Answers

    private func question(multiple: Bool = false, freeText: Bool = true, options: [String] = ["A", "B"]) -> QuestionView {
        QuestionView(
            id: "q", prompt: "Which?", options: options.map { .init(label: $0, description: "") },
            multiple: multiple, freeText: freeText)
    }

    func testAQuestionTakesOneAnswer() {
        let inputs = CardInputs()
        let question = question()
        XCTAssertFalse(inputs.isComplete([question]))
        inputs.pick("A", in: question)
        inputs.pick("B", in: question)
        XCTAssertEqual(inputs.values(for: question), ["B"])
        inputs.type("  Neither ", in: question)
        XCTAssertEqual(inputs.values(for: question), ["Neither"])
        inputs.pick("A", in: question)
        XCTAssertEqual(inputs.values(for: question), ["A"])
    }

    func testSeveralAnswersKeepTheOptionsOrder() {
        let inputs = CardInputs()
        let question = question(multiple: true)
        for pick in ["B", "A"] { inputs.pick(pick, in: question) }
        inputs.type("C", in: question)
        XCTAssertEqual(inputs.values(for: question), ["A", "B", "C"])
        inputs.pick("A", in: question)
        XCTAssertEqual(inputs.values(for: question), ["B", "C"])
        inputs.type("   ", in: question)
        inputs.pick("B", in: question)
        XCTAssertFalse(inputs.isComplete([question]))
    }

    func testAQuestionWithNothingToChooseCanBeAnswered() {
        XCTAssertTrue(CardInputs().isComplete([question(freeText: false, options: [])]))
    }

    // MARK: In the transcript

    func testACardIsDrawnAsTallAsItWasMeasured() {
        for (content, inputs) in GallerySample.cards {
            for width in [320, 700] as [CGFloat] {
                let layout = RowLayout(parts: [.card(content, inputs)])
                let measured = layout.height(of: layout.parts[0], width: width)
                let host = NSHostingView(rootView: AskCard(content: content, inputs: inputs).frame(width: width))
                XCTAssertEqual(host.fittingSize.height, measured, accuracy: 1, "\(content.title) at \(width)")
                XCTAssertGreaterThan(measured, 100)
            }
        }
    }

    /// A whole call the reviewer couldn't read is drawn in full once opened.
    func testAVeryLongCardIsMeasuredInFull() {
        for length in [4_000, 60_000, 250_000] {
            let line = "echo one more line of a long script\\n"
            let lines = length / line.count
            let content = CardContent(
                request: request("Bash", "{\"command\":\"\(String(repeating: line, count: lines))\"}"), place: "", buttons: [])
            let inputs = CardInputs()
            let layout = RowLayout(parts: [.card(content, inputs)])
            XCTAssertLessThan(layout.height(of: layout.parts[0], width: 700), 300)
            inputs.showsAll = true
            XCTAssertGreaterThan(layout.height(of: layout.parts[0], width: 700), CGFloat(lines) * 10)
        }
    }

    func testACardThatCannotBeAnsweredCollapses() {
        for (answered, words) in [(true, "Answered: make test"), (false, "No longer waiting: make test")] {
            let layout = TranscriptLayouts.layout(
                .approval(
                    request: "r", cardId: "c", tool: "Bash", summary: "make test", detail: "{}", warnings: [],
                    canAllowForProject: true, answered: answered, actionable: false, reviewing: nil, blocked: nil, unreviewed: nil),
                actions: TranscriptActions())
            guard case .line(let line) = layout.parts.first else { return XCTFail("not a line") }
            XCTAssertEqual(line.text.string, words)
        }
    }

    /// D33: a call through Aitvaras's tools has its review above the
    /// composer, with the tool's title, the stage and a clock.
    func testAReviewOfAitvarasToolsNamesTheToolAndTicks() {
        let started = Date(timeIntervalSince1970: 1_000)
        for (stage, words) in [(ReviewStage.quick, "quick check"), (.reasoned, "taking a closer look")] {
            let ticking = ReviewStrip.ticking(ToolReviewView(
                title: "Save a memory", reviewing: ReviewingView(stage: stage, startedMs: 1_000_000)))
            XCTAssertEqual(ticking.since, started)
            XCTAssertEqual(
                ticking.text(at: started.addingTimeInterval(64)), "Reviewing Save a memory, \(words)  1:04")
        }
    }

    /// D31: a command with ports is a command, as the core says; a title alone
    /// makes none.
    func testACommandWithPortsShowsAsACommand() {
        let title = "Start a server with port 3000"
        func content(_ command: Bool) -> RequestContent {
            RequestContent(
                tool: title, title: title, summary: "", detail: #"{"command":"npm run dev","ports":[3000]}"#,
                warnings: [], command: command)
        }
        XCTAssertEqual(content(true).command, "npm run dev")
        XCTAssertEqual(content(true).title, title)
        XCTAssertNil(content(false).command)
        XCTAssertTrue(RequestContent.runsCommand("mcp__aitvaras__run_with_ports"))
    }

    /// D31: a server the agent started shows how long it runs.
    func testARunningServerCountsUp() {
        let server = ServerView(id: 1, title: "Server on port 3000", command: "npm run dev", startedMs: 1_000_000)
        XCTAssertEqual(ServerStrip.time(server, at: Date(timeIntervalSince1970: 1_064)), "1:04")
    }

    /// D33: while the reviewer judges a call its row names the wait, with
    /// the stage and a clock; a block is a card with the reason and no
    /// "Always allow".
    func testTheReviewerIsVisibleWhileItRunsAndOnItsCard() {
        let started = Date(timeIntervalSince1970: 1_000)
        func item(reviewing: ReviewingView?, blocked: String?, unreviewed: String? = nil, actionable: Bool) -> TranscriptItem {
            .approval(
                request: "r", cardId: actionable ? "c" : nil, tool: "Bash", summary: "make test", detail: "{}",
                warnings: [], canAllowForProject: false, answered: false, actionable: actionable,
                reviewing: reviewing, blocked: blocked, unreviewed: unreviewed)
        }
        for (stage, words) in [(ReviewStage.quick, "quick check"), (.reasoned, "taking a closer look")] {
            let layout = TranscriptLayouts.layout(
                item(reviewing: ReviewingView(stage: stage, startedMs: 1_000_000), blocked: nil, actionable: false),
                actions: TranscriptActions())
            guard case .line(let line) = layout.parts.first, let ticking = line.ticking else {
                return XCTFail("not a reviewing line")
            }
            if case .running = line.mark {} else { XCTFail("no running dot") }
            XCTAssertEqual(line.text.string, "Bash  make test")
            XCTAssertEqual(ticking.since, started)
            XCTAssertEqual(ticking.text(at: started.addingTimeInterval(64)), "Reviewing, \(words)  1:04")
        }
        let layout = TranscriptLayouts.layout(
            item(reviewing: nil, blocked: "You didn't ask to upload anything.", actionable: true),
            actions: TranscriptActions())
        guard case .card(let content, _) = layout.parts.first, case .request(let request) = content.body else {
            return XCTFail("not a card")
        }
        XCTAssertEqual(request.stopped, "You didn't ask to upload anything.")
        XCTAssertEqual(content.tone, .risk)
        XCTAssertEqual(content.buttons.map(\.title), ["Deny", "Allow once"])

        // Too long for the reviewer: it stopped nothing, so no risk strip.
        let long = TranscriptLayouts.layout(
            item(reviewing: nil, blocked: nil, unreviewed: "Too long to check automatically.", actionable: true),
            actions: TranscriptActions())
        guard case .card(let note, _) = long.parts.first, case .request(let calm) = note.body else {
            return XCTFail("not a card")
        }
        XCTAssertNil(calm.stopped)
        XCTAssertEqual(calm.unreviewed, "Too long to check automatically.")
        XCTAssertNotEqual(note.tone, .risk)
    }

    /// Show all opens a long command in its row, which grows with it; the
    /// warning shows before and after.
    func testALongCommandOpensInItsRow() throws {
        let command = (1...30).map { "step \($0)" }.joined(separator: "\n")
        let input = try JSONSerialization.data(withJSONObject: ["command": command, "description": "Do it all"])
        var toggled = 0
        func layout(_ open: Bool) -> RowLayout {
            TranscriptLayouts.layout(
                .approval(
                    request: "r", cardId: "c", tool: "Bash", summary: "", detail: String(decoding: input, as: UTF8.self),
                    warnings: ["Deletes files"], canAllowForProject: false, answered: false, actionable: true,
                    reviewing: nil, blocked: nil, unreviewed: nil),
                actions: TranscriptActions(), expanded: open) { toggled += 1 }
        }
        XCTAssertGreaterThan(layout(true).height(width: 700), layout(false).height(width: 700) + 300)
        guard case .card(let content, _) = layout(false).parts.first, case .request(let request) = content.body else {
            return XCTFail("not a card")
        }
        XCTAssertEqual(request.shown(all: false).command, "step 1\nstep 2\nstep 3…")
        XCTAssertEqual(request.warnings, ["Deletes files"])
        XCTAssertEqual(content.title, "Run a command")
        try XCTUnwrap(content.toggleAll)()
        XCTAssertEqual(toggled, 1)
    }

    /// #543: the card says exactly what "Always allow" stores, even when the
    /// button is too short for it.
    func testOneCommandIsNamedAsItIsStored() {
        func card(_ command: String?) -> (RequestContent, [String])? {
            let layout = TranscriptLayouts.layout(
                .approval(
                    request: "r", cardId: "c", tool: "bash", summary: "npm test 2>&1 | tail -5",
                    detail: #"{"command":"npm test 2>&1 | tail -5"}"#, warnings: [],
                    canAllowForProject: command != nil, alwaysCommand: command, answered: false,
                    actionable: true, reviewing: nil, blocked: nil, unreviewed: nil),
                actions: TranscriptActions())
            guard case .card(let content, _) = layout.parts.first, case .request(let request) = content.body
            else { return nil }
            return (request, content.buttons.map(\.title))
        }
        XCTAssertEqual(card(nil)?.1, ["Deny", "Allow once"])
        XCTAssertNil(card(nil)?.0.alwaysCommand)
        XCTAssertEqual(card("npm test")?.1, ["Always allow npm test", "Deny", "Allow once"])
        XCTAssertEqual(card("npm test")?.0.alwaysCommand, "npm test")
        let long = "npm run a-script-with-a-very-long-name"
        XCTAssertEqual(card(long)?.1.first, "Always allow this command")
        XCTAssertEqual(card(long)?.0.alwaysCommand, long)
    }

    /// T3: every call is one line until it's opened; then its output shows.
    func testAToolShowsItsOutputOnlyWhenOpened() {
        func parts(_ state: ToolRowState, open: Bool = false) -> Int {
            TranscriptLayouts.layout(
                .tool(
                    name: "Bash", summary: "make", state: state, reason: nil, output: "boom", outputCut: false,
                    warnings: []),
                actions: TranscriptActions(), expanded: open).parts.count
        }
        XCTAssertEqual(parts(.succeeded), 1)
        XCTAssertEqual(parts(.running), 1)
        XCTAssertEqual(parts(.failed), 1)
        XCTAssertEqual(parts(.failed, open: true), 2)
        XCTAssertEqual(parts(.succeeded, open: true), 2)
    }

    /// Finding 6: a search reads "Searched the web: …" wherever it shows.
    func testACallShowsItsPlainWords() throws {
        func text(_ item: TranscriptItem) throws -> String {
            let layout = TranscriptLayouts.layout(item, actions: TranscriptActions())
            guard case .line(let line) = try XCTUnwrap(layout.parts.first) else { return "" }
            return line.text.string
        }
        let row = try text(.tool(
            name: "WebSearch", summary: "tomatoes", state: .succeeded, reason: nil, output: "", outputCut: false,
            warnings: [], label: "Searched the web"))
        XCTAssertTrue(row.contains("Searched the web") && row.contains("tomatoes"), row)
        XCTAssertFalse(row.contains("WebSearch"), row)
        let answered = try text(.approval(
            request: "r", cardId: nil, tool: "WebSearch", summary: "tomatoes", detail: "{}", warnings: [],
            canAllowForProject: false, answered: true, actionable: false, reviewing: nil, blocked: nil,
            label: "Search the web"))
        XCTAssertTrue(answered.contains("Search the web: tomatoes"), answered)
        var entry = GallerySample.call(1, .search, "WebSearch", "tomatoes")
        entry.label = "Searched the web"
        XCTAssertEqual(entry.title, "Searched the web: tomatoes")
        entry.label = nil
        XCTAssertFalse(entry.title.isEmpty, "a core without the words still has the name")
    }

    func testALongNoteWrapsInFull() {
        let layout = TranscriptLayouts.layout(
            .marker(text: String(repeating: "a long note ", count: 40), tone: .warning), actions: TranscriptActions())
        XCTAssertGreaterThan(layout.height(width: 400), 60)
    }
}
