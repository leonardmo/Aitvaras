import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Subchats as the catalog shows them: in the list, above the composer of
/// their parent, and as cards.
struct SubchatSection: View {
    var body: some View {
        sample("A subchat to start") { GallerySample.startCard }
        sample("Waiting for its device, starting, started, couldn't start") { GallerySample.startStates }
        sample("A review with fresh eyes, and nothing to fix") { GallerySample.reviews }
        sample("Suggested next messages") { GallerySample.suggested }
        sample("A subchat's request in its parent") { GallerySample.cardFromSubchat }
        sample("Over another chat: the bar, and the card it opens") { GallerySample.anyChat }
        sample("Above the composer, open and folded") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
                GallerySample.strip(folded: false)
                GallerySample.strip(folded: true)
            }
        }
    }

    private func sample(_ name: String, @ViewBuilder _ content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Caption(name)
            content()
        }
    }
}

extension GallerySample {
    static let folded: FoldedChats = {
        let folded = FoldedChats("folded", defaults: UserDefaults(suiteName: "gallery-sample") ?? .standard)
        if !folded.contains("c7") { folded.toggle("c7") }
        return folded
    }()

    /// The sidebar with subchats: open under one chat, folded under another.
    static var subchatSidebar: SidebarModel {
        SidebarModel(
            projects: [
                project("website", "Website", "globe", [
                    chat("c1", "Fix flaky sync test", "bug", .running),
                    chat("s1", "Check the migration", "database", .needsYou, parent: "c1"),
                    chat("s2", "Run the sync test 20 times", "terminal", .running, parent: "c1"),
                    chat("c2", "Draft release notes", "document", .seen, days: 1),
                ]),
                project("garden", "Garden planner", "house", [
                    chat("c7", "Plan the week", "calendar", .running),
                    chat("s3", "Compare seed prices", "chart", .needsYou, parent: "c7"),
                    chat("s4", "List the tools", "note", .running, parent: "c7"),
                ]),
            ],
            selection: .chat("c1"), now: now)
    }

    static func strip(folded: Bool) -> some View {
        func subchat(
            _ id: String, _ title: String, _ glyph: String, _ state: ChatState, _ step: String, _ urgency: UInt32,
            for seconds: Double? = nil, away: String? = nil
        ) -> PlacedSubchat {
            var chat = chat(id, title, glyph, state).chat
            chat.unseen = state == .finished
            return PlacedSubchat(
                place: .mac,
                row: SubchatRow(
                    chat: chat, step: step, urgency: urgency,
                    sinceMs: seconds.map { UInt64((now.timeIntervalSince1970 - $0) * 1000) }, cards: [], approvals: [],
                    proposals: []),
                away: away)
        }
        return SubchatStrip(
            subchats: [
                subchat("s1", "Check the migration", "database", .needsYou, "Wants to run a command", 0, for: 134),
                subchat("s2", "Run the sync test 20 times", "terminal", .running, "Run 12 of 20", 3, for: 38),
                subchat("s3", "Update the docs", "document", .finished, "Finished", 4),
                subchat("s4", "Compare the logs", "chart", .finished, "Finished", 4),
            ], folded: folded, now: now)
            .padding(AitvarasTokens.Space.md)
            .glassPanel()
    }

    static func start(_ state: WorkerState) -> WorkerCard {
        func choice(_ device: String, _ name: String, _ model: String, _ effort: String) -> WorkerChoice {
            WorkerChoice(
                device: device, name: name, agent: .claudeCode, model: model, effort: effort, worktrees: true, online: true,
                account: "claude@b2", accountName: "Private",
                accountNote: "This chat runs on “Work”, the subchat on “Private”.")
        }
        return WorkerCard(
            id: "s1", creator: "c1", project: "website",
            reason: "The migration can be checked while the test runs.",
            choices: [
                choice("server", "Home server", "Sonnet", "medium"), choice("server", "Home server", "Sonnet", "high"),
                choice("laptop", "Laptop", "Sonnet", "medium"),
            ],
            edit: WorkerEdit(
                brief: "Check that the new migration keeps every row. Run it on a copy of the test database and compare the counts.",
                choice: 0, mode: .auto, worktree: true),
            state: state, allowAuto: true)
    }

    /// A newer model of the chat's kind (#637).
    static var newerModel: some View {
        NewerModelNotice(newer: "Opus 6", current: "Opus 5.6", switchTo: {}, keep: {})
    }

    /// The servers a chat may work on (D42).
    static var servers: some View {
        ServerLines(servers: [ChatServer(name: "home", changes: true), ChatServer(name: "nas", changes: false)]) { _ in }
    }

    static var startCard: some View { WorkerStartCard(card: start(.draft), count: { "1 of 2" }) { _ in } }

    static func review(_ state: ReviewState, canFix: Bool = true) -> ReviewView {
        func lines(_ texts: String...) -> [[MdBlock]] { texts.map { parseMarkdown(text: $0).blocks } }
        let headline = switch state {
        case .running: "Reviewing the changes"
        case .findings: "1 must fix, 1 should fix"
        case .answer: "The review"
        case .clean: "Nothing to fix"
        case .failed: "The review failed"
        case .stopped: "The review was stopped"
        }
        return ReviewView(
            chat: "r1", state: state, headline: headline, by: "By Claude Code, Opus",
            groups: state == .findings ? [
                ReviewGroup(title: "Must fix", findings: lines("`sync.rs:88` drops the last event when the log is empty")),
                ReviewGroup(title: "Should fix", findings: lines("The new test never checks the **second** device")),
            ] : [],
            answer: state == .answer ? parseMarkdown(text: "The change looks right, but the log may be empty.").blocks : [],
            canFix: canFix)
    }

    static var reviews: some View {
        VStack(spacing: AitvarasTokens.Space.md) {
            ReviewCard(review: review(.findings)) { _ in }
            ReviewCard(review: review(.clean)) { _ in }
        }
    }

    static var suggested: some View {
        SuggestedMessages(
            suggestions: ["Run the tests on the phone too", "Explain the change in sync.rs"],
            draft: Draft(.chat(id: "suggested")))
    }

    static var startStates: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            WorkerStartCard(card: start(.waiting)) { _ in }
            WorkerStartCard(card: start(.starting)) { _ in }
            WorkerStartCard(card: start(.started), subchat: "Check the migration") { _ in }
            WorkerStartCard(card: start(.failed)) { _ in }
        }
    }

    static var anyChat: some View {
        let shown = WaitingShown(
            turn: 1, device: "server", deviceName: "Home server", chat: chat("w1", "Check the migration", "database", .needsYou).chat,
            card: .row(row: TranscriptRow(
                seq: 1, item: .plan(request: "r", plan: parseMarkdown(text: ""), answered: false, actionable: true), grouped: false, activity: nil,
                details: false)),
            count: "1 of 2", armed: true, lookInMs: nil)
        var card = cards[0].0
        card.count = nil
        return VStack(spacing: AitvarasTokens.Space.md) {
            WaitingBar(text: "2 chats need you") {}
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                WaitingFrom(shown: shown, open: {}, skip: {}, close: {})
                AskCard(content: card, inputs: cards[0].1)
                    .environment(\.cardSource, CardSource(glyph: "database", title: "Check the migration", overChat: true))
            }
            .padding(AitvarasTokens.Space.md)
            .modifier(WaitingPanelGround())
        }
    }

    static var cardFromSubchat: some View {
        AskCard(content: cards[0].0, inputs: cards[0].1)
            .environment(\.cardSource, CardSource(glyph: "database", title: "Check the migration"))
    }
}
