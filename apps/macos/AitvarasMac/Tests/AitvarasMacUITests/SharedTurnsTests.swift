import AitvarasCore
import Foundation
import XCTest
@testable import AitvarasMacUI

/// design/turns.json: the phone tests the same cases (`SharedTurnsTest.kt`),
/// so a chat reads the same on both.
@MainActor
final class SharedTurnsTests: XCTestCase {
    private static let file = (1...6).reduce(URL(fileURLWithPath: #filePath)) { url, _ in url.deletingLastPathComponent() }
        .appendingPathComponent("design/turns.json")

    private struct Cases: Decodable {
        let place: [Place]
        let summary: [Summary]
        let stuck: [Stuck]
        let requests: [Request]
        let explains: [Explained]
        let publishes: [Publish]
        let servers: [Server]
        let proposalLines: [ProposalLine]
        let proposals: [Proposal]
        let subchatList: [SubchatList]
        let strip: [Strip]
        let starts: [Start]
        let limits: [Limit]
        let waiting: [Waiting]
        let handed: [Handed]
        let suggested: [Suggested]
        let reviews: [Review]
    }

    private struct Suggested: Decodable {
        let name: String
        let suggestions: [String]
        let text: String
        let attachments: Int
        let shown: [String]
    }

    private struct Review: Decodable {
        let name: String
        let state: String
        let canFix: Bool
        let tile: String
        let buttons: [String]
    }

    private struct Handed: Decodable {
        struct Item: Decodable {
            let summary: String
            let from: String?
            let chat: String?
            let line: String
            let text: String
            let instructions: String
            let edited: Bool
        }
        let name: String
        let item: Item
        let row: String
        let note: String?
        let open: [[String]]
        let opens: String?
    }

    private struct Limit: Decodable {
        let name: String
        let reason: String
        let now: String
        let resets: String?
        let title: String
    }

    private struct Waiting: Decodable {
        struct Message: Decodable {
            let held: Bool?
            let waitingOn: String?
            let undelivered: Bool?
            let intoTurn: Bool?
            let fitsTurn: Bool?
        }
        let name: String
        let working: Bool
        let paused: Bool?
        let card: String?
        let message: Message
        let note: String?
        let buttons: [String]
    }

    private struct Explained: Decodable {
        let name: String
        let tool: String
        let input: [String: String]
        let warnings: [String]?
        let state: String
        let text: String?
        let headline: String?
        let note: String?
        let said: String?
        let button: Bool
        let risky: Bool?
    }

    private struct Publish: Decodable {
        let name: String
        let tool: String
        let title: String
        let place: String
        let texts: [[String]]
        let warnings: [String]?
    }

    /// The core's test reads `input` into the rest.
    private struct Server: Decodable {
        let name: String
        let tool: String
        let title: String
        let place: String
        let lines: [[String]]?
        let warnings: [String]?
        let reason: String?
        let command: String?
        let keys: [String]?
        let asks: [[String]]?
        let warns: Bool?
        let buttons: [String]
    }

    private struct SubchatList: Decodable {
        struct Chat: Decodable {
            let id: String
            let parent: String?
            let state: String
            let archived: Bool?
        }
        let name: String
        let chats: [Chat]
        let folded: [String]?
        let rows: [String]
        let status: String?
    }

    private struct Strip: Decodable {
        struct Subchat: Decodable {
            let id: String
            let state: String
            let stuck: Bool?
            let proposalWaits: Bool?
            let urgency: UInt32
        }
        let name: String
        let subchats: [Subchat]
        let title: String
        let shown: [String]
        let more: String?
        let stopAll: Bool
    }

    private struct Start: Decodable {
        let name: String
        let state: String
        let subchat: String?
        let title: String
        let button: String?
        let waits: Bool
    }

    private struct Stuck: Decodable {
        let name: String
        let kind: String
        let seconds: UInt64
        let note: String?
        let title: String
        let button: Bool
    }

    private struct Request: Decodable {
        let name: String
        let tool: String
        let input: [String: String]
        let warnings: [String]?
        let title: String
        let reason: String?
        let command: String
        let more: String?
    }

    private struct Proposal: Decodable {
        let name: String
        let status: String
        let servers: [String]
        let waits: Bool
    }

    private struct ProposalLine: Decodable {
        let name: String
        let answer: String
        let turnedDown: Bool?
        let mayRepeat: Bool?
        let refused: Bool?
        let byParent: Bool?
        let line: String
        let allowAgain: Bool
    }

    private struct Place: Decodable {
        struct Row: Decodable {
            struct Activity: Decodable {
                let first: UInt64?
                let below: UInt64
                let hasDetails: Bool?
            }
            let seq: UInt64
            let item: String
            let grouped: Bool?
            let details: Bool?
            let activity: Activity?
        }
        let name: String
        let rows: [Row]
        let open: [UInt64]?
        let shown: [String]
        let waiting: [String?]?
        /// The turns with a Details button.
        let details: [UInt64]?
    }

    /// A list of a text and what belongs to it.
    private struct Pair<Value: Decodable>: Decodable {
        let text: String
        var values: [Value?] = []

        init(from decoder: Decoder) throws {
            var list = try decoder.unkeyedContainer()
            text = try list.decode(String.self)
            while !list.isAtEnd { values.append(try list.decodeIfPresent(Value.self)) }
        }
    }

    private struct Summary: Decodable {
        let name: String
        let phase: String
        let narration: String?
        let worked: UInt64
        let commands: UInt32?
        let files: UInt32
        let changes: [Pair<UInt32>]?
        let checks: [Pair<Bool>]?
        let alerts: [String]?
        let warned: String?
        let steps: [Pair<String>]?
        let memories: UInt32?
        let open: Bool?
        let title: String
        let color: String
        let said: String?
        let meta: String
        let facts: [String]
    }

    private func cases() throws -> Cases { try JSONDecoder().decode(Cases.self, from: Data(contentsOf: Self.file)) }

    private func activity(_ phase: TurnPhase = .working) -> TurnActivity {
        TurnActivity(
            phase: phase, panel: true, steps: [], entries: [], calls: 1, files: 0, narration: nil, thinking: nil,
            startedMs: nil, stoppedMs: nil, waitedMs: 0)
    }

    private func item(_ kind: String) throws -> TranscriptItem {
        func approval(waits: Bool) -> TranscriptItem {
            .approval(
                request: "r", cardId: waits ? "c" : nil, tool: "Bash", summary: "", detail: "{}", warnings: [],
                canAllowForProject: true, answered: !waits, actionable: waits, reviewing: nil, blocked: nil, unreviewed: nil)
        }
        switch kind {
        case "user": return .user(text: "Go", accepted: true, attachments: [])
        case "handed":
            return .handed(
                summary: "Task from", from: "Release", chat: "a", line: "Go", text: "Go", instructions: "You are a subchat.",
                edited: false)
        case "answer": return .assistant(answer: parseMarkdown(text: "Done"), commentary: false)
        case "tool":
            return .tool(
                name: "Read", summary: "a.rs", state: .succeeded, reason: nil, output: "", outputCut: false, warnings: [],
                flagged: nil, memory: nil)
        case "approval": return approval(waits: true)
        case "answered": return approval(waits: false)
        case "plan": return .plan(request: "p", plan: parseMarkdown(text: "Plan"), answered: false, actionable: true)
        case "reconnected": return .marker(text: "Connection was lost, continued automatically", tone: .info)
        case "question": return .questions(request: "q", questions: [], answered: false, actionable: true)
        default: throw XCTSkip("unknown item \(kind)")
        }
    }

    /// Never a bubble, and the name leads to the chat.
    func testWhatTheUserDidntTypeSaysTheSame() throws {
        let cases = try cases().handed
        XCTAssertFalse(cases.isEmpty)
        for given in cases {
            let item = given.item
            var opened: [String] = []
            var actions = TranscriptActions()
            actions.openChat = { opened.append($0) }
            let row = TranscriptItem.handed(
                summary: item.summary, from: item.from, chat: item.chat, line: item.line, text: item.text,
                instructions: item.instructions, edited: item.edited)
            let closed = TranscriptLayouts.layout(row, actions: actions)
            guard closed.parts.count == 1, case .line(let line) = closed.parts[0], case .plain = closed.style else {
                return XCTFail(given.name)
            }
            XCTAssertEqual(line.text.string, given.row, given.name)
            XCTAssertEqual(line.trailing?.string, given.note, given.name)
            line.text.enumerateAttribute(.link, in: NSRange(location: 0, length: line.text.length)) { link, range, _ in
                guard let link else { return }
                XCTAssertEqual((line.text.string as NSString).substring(with: range), item.from, given.name)
                let field = QuietLineView(line).subviews.compactMap { $0 as? FileLinkField }.first
                field?.open(link)
            }
            XCTAssertEqual(opened, given.opens.map { [$0] } ?? [], given.name)
            let open = TranscriptLayouts.layout(row, actions: actions, expanded: true)
            let texts = open.parts.compactMap { if case .text(let text) = $0 { text.string } else { nil } }
            XCTAssertEqual(texts, given.open.flatMap { $0.filter { !$0.isEmpty } }, given.name)
        }
    }

    func testRowsAndPanelsHaveTheSamePlace() throws {
        let places = try cases().place
        XCTAssertFalse(places.isEmpty)
        for place in places {
            let rows = try place.rows.map { row in
                let turn = row.activity.map { given in
                    var turn = activity()
                    turn.first = given.first ?? row.seq
                    turn.below = given.below
                    turn.hasDetails = given.hasDetails ?? true
                    return turn
                }
                return TranscriptRow(
                    seq: row.seq, item: try item(row.item), grouped: row.grouped ?? false, activity: turn,
                    details: row.details ?? false)
            }
            let controller = TranscriptListController(request: { _ in }, motion: .instant)
            controller.apply([
                .reset(
                    rows: rows, total: rows.last?.seq ?? 0, newer: 0, live: TranscriptLive(state: .running), streaming: nil)
            ])
            for turn in place.open ?? [] { controller.toggleDetails(turn) }
            XCTAssertEqual(controller.shown, place.shown, place.name)
            if let details = place.details {
                XCTAssertEqual(rows.map(\.seq).filter { controller.panels[$0]?.hasDetails == true }, details, place.name)
            }
            let seqs = rows.map(\.seq).filter { controller.waiting.contains($0) }
            XCTAssertEqual(seqs.map { controller.waiting.count(of: .row($0)) }, place.waiting ?? [], place.name)
        }
    }

    func testASummarySaysTheSame() throws {
        let phases: [String: TurnPhase] = ["finished": .finished, "stopped": .stopped, "failed": .failed]
        let states: [String: ActivityStepState] = ["done": .done, "active": .active, "pending": .pending]
        let summaries = try cases().summary
        XCTAssertFalse(summaries.isEmpty)
        for summary in summaries {
            var turn = activity(try XCTUnwrap(phases[summary.phase]))
            turn.steps = try (summary.steps ?? []).map {
                ActivityStep(text: $0.text, state: try XCTUnwrap(states[$0.values.first.flatMap { $0 } ?? ""]))
            }
            turn.files = summary.files
            turn.narration = summary.narration
            turn.startedMs = 1_000
            turn.stoppedMs = 1_000 + summary.worked * 1_000
            turn.commands = summary.commands ?? 0
            turn.memories = summary.memories ?? 0
            turn.alerts = summary.alerts ?? []
            turn.open = summary.open ?? false
            turn.warned = summary.warned
            turn.changes = (summary.changes ?? []).map { FileChange(path: $0.text, added: $0.values[0], removed: $0.values[1]) }
            turn.checks = (summary.checks ?? []).map { CheckResult(command: $0.text, passed: $0.values[0]) }
            let model = TurnPanelModel(turn, automatic: false)
            XCTAssertEqual(model.title(at: Date()), summary.title, summary.name)
            XCTAssertEqual(model.narration, summary.said, summary.name)
            XCTAssertEqual(TurnSummary.tint(turn).rawValue, summary.color, summary.name)
            XCTAssertEqual(TurnSummary(model: model).meta, summary.meta, summary.name)
            XCTAssertEqual(TurnSummary.facts(turn).map(line), summary.facts, summary.name)
        }
    }

    func testATurnThatDoesntGetOnSaysTheSame() throws {
        let kinds: [String: StuckKind] = ["silent": .silent, "network": .network, "provider": .provider]
        let cases = try cases().stuck
        XCTAssertFalse(cases.isEmpty)
        for stuck in cases {
            var turn = activity()
            turn.stuck = TurnStuck(kind: try XCTUnwrap(kinds[stuck.kind]), sinceMs: 1_000, note: stuck.note)
            let model = TurnPanelModel(turn, automatic: false)
            model.stopAndContinue = {}
            XCTAssertEqual(model.title(at: Date(timeIntervalSince1970: Double(1 + stuck.seconds))), stuck.title, stuck.name)
            XCTAssertEqual(model.offersStop, stuck.button, stuck.name)
        }
    }

    func testTheSameRequestReadsTheSame() throws {
        let requests = try cases().requests
        XCTAssertFalse(requests.isEmpty)
        for request in requests {
            let input = String(decoding: try JSONEncoder().encode(request.input), as: UTF8.self)
            let warnings = request.warnings ?? []
            let content = RequestContent(tool: request.tool, summary: "", detail: input, warnings: warnings)
            XCTAssertEqual(content.title, request.title, request.name)
            let shown = content.shown(all: false)
            XCTAssertEqual(shown.said, request.reason, request.name)
            XCTAssertEqual(shown.command, request.command, request.name)
            XCTAssertEqual(content.more, request.more, request.name)
            XCTAssertEqual(content.warnings, warnings, request.name)
            XCTAssertEqual(content.shown(all: true).command, request.input["command"], request.name)
            XCTAssertNil(content.detail, request.name)
        }
    }

    func testAnExplanationReadsTheSame() throws {
        let explains = try cases().explains
        XCTAssertFalse(explains.isEmpty)
        for explained in explains {
            let input = String(decoding: try JSONEncoder().encode(explained.input), as: UTF8.self)
            let content = RequestContent(
                tool: explained.tool, summary: "", detail: input, warnings: explained.warnings ?? [])
            let states: [String: Explaining.State] = [
                "running": .running, "done": .done(explained.text ?? ""), "failed": .failed("why"), "off": .off,
            ]
            let words = content.head(states[explained.state])
            XCTAssertEqual(words.headline, explained.headline, explained.name)
            XCTAssertEqual(words.note, explained.note, explained.name)
            XCTAssertEqual(words.said, explained.said, explained.name)
            XCTAssertEqual(words.retries, explained.button, explained.name)
            XCTAssertEqual(content.warnings, explained.warnings ?? [], explained.name)
            XCTAssertEqual(content.risky, explained.risky ?? false, explained.name)
        }
    }

    /// The core's test reads the same cases up to the card's data; here all of
    /// it shows, whole.
    func testWhatIsSentShowsWhole() throws {
        let cases = try cases().publishes
        XCTAssertFalse(cases.isEmpty)
        for sent in cases {
            let raw = sent.texts.map { [$0[0], $0[1].replacingOccurrences(of: "⟨U+202E⟩", with: "\u{202E}")] }
            let pushes = sent.tool == "aitvaras_git_push"
            let publish = PublishView(
                pushes: pushes, place: sent.place, texts: raw.map { PublishText(label: $0[0], text: $0[1]) })
            let content = RequestContent(
                tool: sent.title, title: sent.title, summary: "s", detail: "{\"text\":\"x\"}", warnings: sent.warnings ?? []
            ).publishing(publish, title: sent.title)
            XCTAssertEqual(content.title, sent.title, sent.name)
            XCTAssertEqual(content.reason, sent.place, sent.name)
            XCTAssertEqual(content.texts.map { [$0.label, $0.text] }, sent.texts, sent.name)
            XCTAssertEqual(content.symbol, pushes ? "arrow.up" : "text.bubble", sent.name)
            XCTAssertNil(content.detail, sent.name)
            XCTAssertNil(content.more, sent.name)
            XCTAssertEqual(content.risky, sent.warnings != nil, sent.name)
        }
    }

    /// A server's card says all the core says, and has its own answers.
    func testTheSameServerCards() throws {
        let cases = try cases().servers
        XCTAssertFalse(cases.isEmpty)
        for card in cases {
            let lines = card.lines ?? []
            let asks = (card.asks ?? []).map { ServerChoiceView(server: $0[0], place: $0[1], change: $0[2] == "change") }
            let warns = card.warns == true
            // The core sends the labels of a question about whose server it is.
            let labels = warns ? Array(card.buttons.reversed()) : card.buttons
            let confirm = card.tool == "aitvaras_server" || !asks.isEmpty
                ? nil : ServerConfirmView(yes: labels[1], no: labels[0], warns: warns)
            let view = ServerAskView(
                place: card.place, lines: lines.map { PublishText(label: $0[0], text: $0[1]) }, reason: card.reason,
                command: card.command, keys: card.keys ?? [], asks: asks, canAlways: !asks.isEmpty, confirm: confirm)
            let content = RequestContent(
                tool: card.title, title: card.title, summary: "s", detail: "{\"command\":\"x\"}",
                warnings: card.warnings ?? []
            ).onServer(view, title: card.title)
            XCTAssertEqual(content.title, card.title, card.name)
            XCTAssertEqual(content.reason ?? "", card.place, card.name)
            XCTAssertEqual(content.command, card.command, card.name)
            XCTAssertNil(content.detail, card.name)
            // A command there is explained like any other (D30); a question about a server isn't.
            XCTAssertEqual(RequestContent.runsCommand("mcp__aitvaras__\(card.tool)"), card.command != nil, card.name)
            XCTAssertEqual(
                content.head(.done("Lists files.")).headline, card.command == nil ? card.title : "Lists files.", card.name)
            let extra = [card.reason, card.keys?.joined(separator: "\n")].compactMap(\.self)
            XCTAssertEqual(content.texts.map(\.text), lines.map { $0[1] } + extra, card.name)
            XCTAssertEqual(content.risky, card.warnings != nil || warns, card.name)
            // Each button does what it says.
            var sent: [String] = []
            let inputs = CardInputs()
            let shown = view.buttons(
                inputs, deny: { sent.append("no") }, approve: { sent.append("yes") },
                allow: { sent.append("\($0) \($1) \($2)") })
            guard let shown else {
                XCTAssertEqual(card.buttons, ["Deny", "Allow once"], card.name)
                continue
            }
            XCTAssertEqual(shown.map(\.title), card.buttons, card.name)
            XCTAssertEqual(shown.map { $0.kind == .primary }, shown.indices.map { $0 == shown.count - 1 }, card.name)
            for button in shown { button.action() }
            let expected = card.buttons.map {
                switch $0 {
                case "Only look": #"["home"] [] false"#
                case "Look and change": #"[] ["home"] false"#
                case "Allow": #"["backup"] ["home"] false"#
                case "Contact it", "Yes, it's mine", "Connect anyway": "yes"
                default: "no"
                }
            }
            XCTAssertEqual(sent, expected, card.name)
            guard asks.count > 1 else { continue }
            inputs.servers[asks[0]] = .not
            inputs.servers.always = true
            shown.last?.action()
            XCTAssertEqual(sent.last, #"["backup"] [] true"#, card.name)
            inputs.servers[asks[1]] = .not
            XCTAssertFalse(inputs.servers.any(asks), card.name)
        }
        XCTAssertEqual(ServerLines.words(ChatServer(name: "home", changes: true)), "home: look and change")
        XCTAssertEqual(ServerLines.words(ChatServer(name: "nas", changes: false)), "nas: only look")
    }

    /// Whose no it was, and that only the user takes it back.
    func testAProposalsLineSaysTheSame() throws {
        let answers: [String: ProposalAnswer] = ["waiting": .waiting, "approved": .approved, "rejected": .rejected]
        let lines = try cases().proposalLines
        XCTAssertFalse(lines.isEmpty)
        for line in lines {
            var actions = TranscriptActions()
            actions.allowProposalAgain = { _, _ in }
            let layout = TranscriptLayouts.proposalLine(
                ProposalLineView(
                    id: "p", revision: 1, answer: try XCTUnwrap(answers[line.answer]), mayRepeat: line.mayRepeat ?? false,
                    changes: [ProposalChangeView(label: "Language", before: "English", after: "German", warning: nil, connect: nil)],
                    turnedDown: line.turnedDown ?? false, refused: line.refused ?? false, byParent: line.byParent ?? false),
                actions: actions, expanded: false, toggle: {})
            XCTAssertEqual(layout.fields.first?.text.string, line.line, line.name)
            let button = if case .buttons? = layout.parts.last { true } else { false }
            XCTAssertEqual(button, line.allowAgain, line.name)
        }
    }

    func testTheSameProposalsWait() throws {
        let proposals = try cases().proposals
        XCTAssertFalse(proposals.isEmpty)
        for proposal in proposals {
            let servers = proposal.servers.map {
                ProposalServerView(id: "s", name: "s", status: $0, tools: [], hosted: false, needsSignIn: false, keys: [], otherKeys: [], hasKey: false, problem: nil)
            }
            let view = ProposalView(
                id: "p", revision: 1, status: proposal.status, mayRepeat: false, changes: [], fields: [], servers: servers)
            XCTAssertEqual(view.waits, proposal.waits, proposal.name)
        }
    }

    private func chat(
        _ id: String, _ state: String, parent: String? = nil, archived: Bool = false, stuck: Bool = false
    ) throws -> PlacedChat {
        let states: [String: ChatState] = [
            "running": .running, "needsYou": .needsYou, "finished": .finished, "failed": .failed, "seen": .seen,
        ]
        var chat = GallerySample.chat(id, id, "bug", try XCTUnwrap(states[state]), parent: parent).chat
        chat.archived = archived
        chat.stuck = stuck ? .silent : nil
        return PlacedChat(place: .mac, chat: chat)
    }

    func testSubchatsStandUnderTheirParent() throws {
        let lists = try cases().subchatList
        XCTAssertFalse(lists.isEmpty)
        for list in lists {
            let chats = try list.chats.map { try chat($0.id, $0.state, parent: $0.parent, archived: $0.archived ?? false) }
            let nodes = ChatNode.visible(
                ChatNode.tree(chats.filter { !$0.chat.archived }), showAll: false, selected: nil)
            var status: String?
            let rows = nodes.flatMap { node -> [String] in
                let id = node.chat.chat.id
                guard list.folded?.contains(id) == true else { return [id] + node.subchats.map { "> \($0.chat.id)" } }
                status = node.status()?.text
                return ["\(id) (\(node.subchats.count))"]
            }
            XCTAssertEqual(rows, list.rows, list.name)
            XCTAssertEqual(status, list.status, list.name)
        }
    }

    func testTheStripSaysTheSame() throws {
        let strips = try cases().strip
        XCTAssertFalse(strips.isEmpty)
        for strip in strips {
            let rows = try strip.subchats.map {
                var chat = try chat($0.id, $0.state, stuck: $0.stuck ?? false).chat
                chat.proposalWaits = $0.proposalWaits ?? false
                return PlacedSubchat(
                    place: .mac,
                    row: SubchatRow(
                        chat: chat, step: "", urgency: $0.urgency,
                        sinceMs: nil, cards: [], approvals: [], proposals: []))
            }
            let model = SubchatStripModel(subchats: Subchats.merged(rows))
            XCTAssertEqual(model.title, strip.title, strip.name)
            XCTAssertEqual(model.shown.map(\.id), strip.shown, strip.name)
            XCTAssertEqual(model.more, strip.more, strip.name)
            XCTAssertEqual(model.canStop, strip.stopAll, strip.name)
        }
    }

    func testAStartSaysTheSame() throws {
        let states: [String: WorkerState] = [
            "draft": .draft, "waiting": .waiting, "starting": .starting, "started": .started, "failed": .failed,
        ]
        let starts = try cases().starts
        XCTAssertFalse(starts.isEmpty)
        for start in starts {
            let card = SubchatStart(
                card: GallerySample.start(try XCTUnwrap(states[start.state])), subchat: start.subchat)
            XCTAssertEqual(card.title, start.title, start.name)
            XCTAssertEqual(card.action?.rawValue, start.button, start.name)
            XCTAssertEqual(card.waits, start.waits, start.name)
        }
    }

    func testSuggestedMessagesShowTheSame() throws {
        let cases = try cases().suggested
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            XCTAssertEqual(
                SuggestedMessages.shown(one.suggestions, text: one.text, attachments: one.attachments), one.shown, one.name)
        }
    }

    func testAReviewOffersTheSame() throws {
        let states: [String: ReviewState] = [
            "running": .running, "findings": .findings, "answer": .answer, "clean": .clean, "failed": .failed,
            "stopped": .stopped,
        ]
        let reviews = try cases().reviews
        XCTAssertEqual(Set(reviews.map(\.state)), Set(states.keys))
        for one in reviews {
            let words = ReviewWords(review: GallerySample.review(try XCTUnwrap(states[one.state]), canFix: one.canFix))
            XCTAssertEqual(words.finished ? "finished" : "neutral", one.tile, one.name)
            XCTAssertEqual(
                words.actions.map { $0.rawValue + (words.isOn($0) ? "" : " (off)") }, one.buttons, one.name)
        }
    }

    func testAWaitingMessageSaysTheSame() throws {
        let waiting = try cases().waiting
        XCTAssertFalse(waiting.isEmpty)
        for one in waiting {
            let said = one.message
            let message = QueuedMessage(
                id: "a", text: "Hi", held: said.held ?? false, waitingOn: said.waitingOn, undelivered: said.undelivered ?? false,
                intoTurn: said.intoTurn ?? false, fitsTurn: said.fitsTurn ?? false)
            let card = one.card.map {
                HandoverCardView(queued: "a", summarizeBlocked: nil, summarizing: $0 == "summarizing", failed: nil)
            }
            XCTAssertEqual(message.note(working: one.working, paused: one.paused ?? false, card: card), one.note, one.name)
            XCTAssertEqual(message.ways(working: one.working, card: card).map(\.rawValue), one.buttons, one.name)
        }
        XCTAssertEqual(WaitingWay.inBetween.action("a"), .sendQueuedIntoTurn(id: "a"))
        XCTAssertEqual(WaitingWay.interrupt.action("a"), .sendQueuedNow(id: "a"))
    }

    func testAUsageLimitSaysWhichAndWhen() throws {
        let limits = try cases().limits
        XCTAssertFalse(limits.isEmpty)
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "UTC"))
        for one in limits {
            let resets = try one.resets.map { try UInt64(Date($0, strategy: .iso8601).timeIntervalSince1970 * 1000) }
            let limit = UsageLimitOptions(autoContinue: true, continuesAtMs: resets, keepAwake: false, continueWith: [])
            let title = StopRow.limitTitle(
                limit, reason: one.reason, now: try Date(one.now, strategy: .iso8601), calendar: calendar,
                locale: Locale(identifier: "en_US"))
            XCTAssertEqual(title.replacingOccurrences(of: "\u{202F}", with: " "), one.title, one.name)
        }
    }

    private func line(_ fact: TurnSummary.Fact) -> String {
        let kind = switch fact.kind {
        case .files: "files"
        case .file: "file"
        case .passed: "passed"
        case .failed: "failed"
        case .unknown: "unknown"
        case .alert: "alert"
        case .warned: "warned"
        case .open: "open"
        case .memory: "memory"
        }
        guard let added = fact.added, let removed = fact.removed else { return "\(kind) \(fact.text)" }
        return "\(kind) \(fact.text) +\(added) −\(removed)"
    }
}
