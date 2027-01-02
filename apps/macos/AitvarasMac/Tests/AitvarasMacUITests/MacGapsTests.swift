import AitvarasCore
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// What the phone had first (#535): the activity page by day, how a card was
/// decided, news about chats on other devices.
@MainActor
final class MacGapsTests: XCTestCase {
    // MARK: Activity

    private var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Europe/Berlin")!
        return calendar
    }

    private func ms(_ day: Int, _ hour: Int = 12) -> UInt64 {
        let date = Calendar.current.date(from: DateComponents(year: 2026, month: 12, day: day, hour: hour))!
        return UInt64(date.timeIntervalSince1970 * 1000)
    }

    private func entry(_ seq: UInt64, day: Int) -> ActivityRow {
        var row = row(seq)
        row.createdMs = ms(day)
        return row
    }

    private func shape(_ harness: ListHarness) -> [String] {
        harness.controller.items.map {
            switch $0 {
            case .day(let day): "day \(Calendar.current.component(.day, from: day))"
            case .entry(let seq): "\(seq)"
            }
        }
    }

    func testTheNewestEntryIsFirstUnderItsDay() {
        let harness = ListHarness()
        harness.apply([.reset(rows: [entry(1, day: 14), entry(2, day: 14), entry(3, day: 15)], total: 3, newer: 0)])
        XCTAssertEqual(shape(harness), ["day 15", "3", "day 14", "2", "1"])
        // The same day goes on under its title; a new day gets its own; what is trimmed takes its day along.
        harness.apply([.append(rows: [entry(4, day: 15), entry(5, day: 16)]), .trimFront(count: 2), .counts(total: 5, newer: 0)])
        XCTAssertEqual(shape(harness), ["day 16", "5", "day 15", "4", "3"])
        XCTAssertEqual(harness.table.numberOfRows, 5)
        harness.apply([.prepend(rows: [entry(2, day: 14)])])
        XCTAssertEqual(shape(harness), ["day 16", "5", "day 15", "4", "3", "day 14", "2"])
        harness.apply([.reset(rows: [], total: 0, newer: 0)])
        XCTAssertEqual(harness.table.numberOfRows, 0)
    }

    /// A clock that was set back must not lose or repeat an entry.
    func testAClockThatWentBackKeepsEveryEntry() {
        let harness = ListHarness()
        harness.apply([.reset(rows: [entry(1, day: 15), entry(2, day: 14), entry(3, day: 15)], total: 3, newer: 0)])
        harness.apply([.append(rows: [entry(4, day: 14)]), .counts(total: 4, newer: 0)])
        XCTAssertEqual(shape(harness), ["day 14", "4", "day 15", "3", "day 14", "2", "day 15", "1"])
        XCTAssertEqual(harness.table.numberOfRows, 8)
    }

    func testADayIsNamed() {
        let now = calendar.date(from: DateComponents(year: 2026, month: 12, day: 16, hour: 0, minute: 5))!
        func name(_ year: Int, _ month: Int, _ day: Int) -> String {
            let date = calendar.date(from: DateComponents(year: year, month: month, day: day))!
            return ActivityWords.day(date, now: now, calendar: calendar, locale: Locale(identifier: "en_US"))
        }
        XCTAssertEqual(name(2026, 12, 16), "Today")
        XCTAssertEqual(name(2026, 12, 15), "Yesterday")
        XCTAssertEqual(name(2026, 12, 14), "Monday, December 14")
        XCTAssertEqual(name(2025, 12, 14), "December 14, 2025")
        XCTAssertEqual(
            ActivityWords.line("Fix the test", "Website", "Ran automatically"), "Fix the test, Website, ran automatically")
        XCTAssertEqual(ActivityWords.line(nil, "Website", "Ran automatically"), "Website, ran automatically")
        XCTAssertEqual(ActivityWords.line(nil, nil, "Ran automatically"), "Ran automatically")
    }

    // MARK: Cards

    private func quiet(_ item: TranscriptItem, expanded: Bool = false) throws -> (QuietLine, RowLayout) {
        let layout = TranscriptLayouts.layout(item, actions: TranscriptActions(), expanded: expanded)
        guard case .line(let line) = layout.parts.first else { throw NotALine() }
        return (line, layout)
    }

    private struct NotALine: Error {}

    private func symbol(_ line: QuietLine) -> String? {
        if case .symbol(let name, _) = line.mark { name } else { nil }
    }

    func testADecidedCardSaysHowAndWhere() throws {
        for (settled, words, mark) in [
            (SettledView(words: "Allowed on Phone", mark: .yes), "Allowed on Phone: make test", "checkmark"),
            (SettledView(words: "Denied", mark: .no), "Denied: make test", "xmark"),
            (SettledView(words: "No longer waiting", mark: .gone), "No longer waiting: make test", "clock"),
        ] {
            let (line, _) = try quiet(.approval(
                request: "r", cardId: nil, tool: "Bash", summary: "make test", detail: "{}", warnings: [],
                canAllowForProject: true, answered: true, actionable: false, reviewing: nil, blocked: nil,
                settled: settled))
            XCTAssertEqual(line.text.string, words)
            XCTAssertEqual(symbol(line), mark)
        }
    }

    func testAnAnsweredPlanIsOneLineWithItsTextOnShow() throws {
        let plan = TranscriptItem.plan(
            request: "p", plan: parseMarkdown(text: "# Steps\n\nWait for the event."), answered: true, actionable: false,
            settled: SettledView(words: "Approved on Phone", mark: .yes))
        let (folded, layout) = try quiet(plan)
        XCTAssertEqual(folded.text.string, "Approved on Phone: plan")
        XCTAssertEqual(folded.button?.title, "Show")
        XCTAssertEqual(layout.parts.count, 1)
        let (open, whole) = try quiet(plan, expanded: true)
        XCTAssertEqual(open.button?.title, "Hide")
        XCTAssertGreaterThan(whole.parts.count, 1)
    }

    /// The picture stands on the other device, like the card's own.
    func testAnOpenedPlanOffersItsPictures() throws {
        let source = ImageSource.elsewhere(reference: "a.png", width: 800, height: 400, bytes: 10, version: "1", small: false)
        let picture = MdBlock(quote: 0, depth: 0, marker: nil, kind: .image(alt: "sketch", source: source, link: nil))
        let plan = TranscriptItem.plan(
            request: "p", plan: Markdown(text: "", blocks: [picture]), answered: true, actionable: false,
            settled: SettledView(words: "Approved", mark: .yes))
        var asked: [UInt64] = []
        var actions = TranscriptActions()
        actions.picture = { seq, _ in
            asked.append(seq)
            return nil
        }
        _ = TranscriptLayouts.layout(plan, actions: actions, seq: 7, expanded: true)
        XCTAssertEqual(asked, [7])
    }

    /// What was answered for each of the user's servers can be longer than
    /// the line: all of it is in the tooltip.
    func testActivitySaysWhatWasChosenForEachServer() {
        let words = "Ran after you chose on Phone: “home” look and change, “backup” not allowed"
        var entry = row(1)
        entry.outcomeText = words
        let view = ActivityRowView()
        view.show(entry, highlighted: false)
        let line = "r" + words.dropFirst()
        XCTAssertEqual(ActivityWords.line(nil, "Website", words), "Website, " + line)
        XCTAssertTrue(view.toolTip?.contains(words) == true, view.toolTip ?? "none")
    }

    func testTheCatchUpCardSaysWhatStopsIt() {
        XCTAssertEqual(AppSession.filesStayed(1, on: "Server"), "The message's file stayed on Server. Add it again to send it.")
        XCTAssertEqual(AppSession.filesStayed(2, on: "Server"), "The message's 2 files stayed on Server. Add them again to send them.")
        func content(_ card: HandoverCardView, everything: Bool = true, answer: @escaping (HandoverChoice) -> Void = { _ in }) -> CardContent {
            HandoverCard.content(
                HandoverView(
                    from: .claudeCode, to: .codex, messages: 212, tokens: 80_000, budget: 50_000, overBudget: true,
                    everything: everything, card: card), card, answer: answer)
        }
        func note(_ content: CardContent) -> String? { if case .note(let note) = content.body { note } else { nil } }
        var chosen: [HandoverChoice] = []
        let card = content(HandoverCardView(queued: nil, summarizeBlocked: nil, summarizing: false, failed: nil)) { chosen.append($0) }
        XCTAssertEqual(card.buttons.map(\.title), ["Cancel", "Shorten", "Send everything", "Summarize with Claude Code"])
        XCTAssertTrue(card.buttons.allSatisfy { $0.blocked == nil })
        card.buttons.forEach { $0.action() }
        XCTAssertEqual(chosen, [.cancel, .shorten, .everything, .summarize])

        let blocked = content(HandoverCardView(queued: nil, summarizeBlocked: "Signed out", summarizing: false, failed: nil), everything: false)
        XCTAssertEqual(blocked.buttons.map(\.blocked), [nil, nil, "Signed out"])
        XCTAssertEqual(note(blocked), "Signed out")
        let writing = content(HandoverCardView(queued: nil, summarizeBlocked: nil, summarizing: true, failed: nil))
        XCTAssertTrue(writing.buttons.allSatisfy { $0.blocked != nil }, "one answer is under way")
        let failed = content(HandoverCardView(queued: nil, summarizeBlocked: nil, summarizing: false, failed: "timeout"))
        XCTAssertEqual(note(failed), "The summary didn't arrive: timeout")
    }

    // MARK: Notifications

    private func chat(_ state: ChatState, unseen: Bool = false, archived: Bool = false) -> ChatSummary {
        var chat = GallerySample.chat("c", "Fix flaky sync test", "chat", state).chat
        (chat.unseen, chat.archived) = (unseen, archived)
        return chat
    }

    func testWhatIsNewsAboutAChat() {
        func news(_ before: ChatSummary?, _ after: ChatSummary?) -> ChatNews {
            .between([before].compactMap { $0 }, [after].compactMap { $0 })
        }
        XCTAssertEqual(news(chat(.running), chat(.needsYou)).news.count, 1)
        XCTAssertEqual(news(nil, chat(.needsYou)).news.count, 1)
        XCTAssertEqual(news(chat(.needsYou), chat(.needsYou)), ChatNews())
        XCTAssertEqual(news(chat(.running), chat(.failed, unseen: true)).news.count, 1)
        XCTAssertEqual(news(chat(.running), chat(.finished)).news.count, 0, "somebody saw it")
        XCTAssertEqual(news(chat(.running), chat(.needsYou, archived: true)).news.count, 0)
        XCTAssertEqual(news(chat(.needsYou), chat(.running)).settled, ["c"])
        XCTAssertEqual(news(chat(.finished, unseen: true), chat(.seen)).settled, ["c"])
        XCTAssertEqual(news(chat(.needsYou), nil).settled, ["c"])
        let first = ChatNews.standing([chat(.needsYou), chat(.finished, unseen: true), chat(.needsYou, archived: true)])
        XCTAssertEqual(first.news, [chat(.needsYou)])
        XCTAssertTrue(first.standing)
    }

    private final class Desk {
        var notifies = true, inFront = false, looking = false
        var posted: [(NotificationRequest, SidebarSelection)] = []
        var withdrawn: [String] = []
        var asked = 0
        var time: AsyncStream<Bool>
        let isTime: AsyncStream<Bool>.Continuation
        init() { (time, isTime) = AsyncStream.makeStream() }
    }

    private func notices(_ desk: Desk) -> ChatNotices {
        ChatNotices(
            now: .init(
                notifies: { desk.notifies }, sound: { false }, inFront: { desk.inFront }, looksAt: { _, _ in desk.looking }),
            time: { _ in
                desk.asked += 1
                for await isTime in desk.time { return isTime }
                return false
            },
            post: { desk.posted.append(($0, $1)) }, withdraw: { desk.withdrawn += $0 })
    }

    private func settle() async { for _ in 0..<20 { await Task.yield() } }

    func testNewsWaitsForItsTimeAndSaysTheLatest() async {
        let desk = Desk()
        let notices = notices(desk)
        notices.tell("server", name: "Home server", ChatNews(news: [chat(.needsYou)]))
        await settle()
        XCTAssertTrue(desk.posted.isEmpty, "the user is active elsewhere")
        notices.tell("server", name: "Home server", ChatNews(news: [chat(.failed, unseen: true)]))
        desk.isTime.yield(true)
        await settle()
        XCTAssertEqual(desk.asked, 1)
        XCTAssertEqual(desk.posted.map(\.0.body), ["Failed on Home server"])
        XCTAssertEqual(desk.posted.first?.0.id, "chat-server-c")
        XCTAssertEqual(desk.posted.first?.0.silent, true)
        XCTAssertEqual(desk.posted.first?.1, .chat("c", on: .device("server")))
    }

    func testWhatWasAnsweredOrIsLookedAtNeverShows() async {
        let desk = Desk()
        let notices = notices(desk)
        let news = ChatNews(news: [chat(.needsYou)])
        notices.tell("server", name: "Home server", news)
        await settle()
        notices.tell("server", name: "Home server", ChatNews(settled: ["c"]))
        XCTAssertEqual(desk.withdrawn, ["chat-server-c"])
        notices.tell("server", name: "Home server", news)
        await settle()
        notices.forget("server")
        desk.looking = true
        notices.tell("server", name: "Home server", news)
        desk.looking = false
        desk.notifies = false
        notices.tell("server", name: "Home server", news)
        desk.notifies = true
        desk.inFront = true
        var standing = news
        standing.standing = true
        notices.tell("server", name: "Home server", standing)
        desk.isTime.yield(true)
        await settle()
        XCTAssertTrue(desk.posted.isEmpty)
        // Turned off while it waited.
        desk.inFront = false
        notices.tell("server", name: "Home server", news)
        await settle()
        desk.notifies = false
        desk.isTime.yield(true)
        await settle()
        XCTAssertTrue(desk.posted.isEmpty)
    }

    func testANotificationKnowsWhereItLeads() {
        for target in [SidebarSelection.chat("c", on: .mac), .chat("c", on: .device("server")), .devices] {
            XCTAssertEqual(NoticeTarget.read(NoticeTarget.info(target)), target)
        }
        XCTAssertNil(NoticeTarget.read(["chat": 3]))
        func of(_ id: String, chat: String?) -> SidebarSelection? {
            NoticeTarget.of(NotificationRequest(id: id, title: "", body: "", needsYou: true, chat: chat, silent: false))
        }
        XCTAssertEqual(of("card", chat: "c"), .chat("c", on: .mac))
        XCTAssertEqual(of("device-waiting-x", chat: nil), .devices)
        XCTAssertNil(of("update", chat: nil))
    }

    /// The press started the app: there is no window yet.
    func testAPressBeforeTheWindowIsKept() {
        let notifier = MacNotifier(enabled: false)
        notifier.press(.devices)
        var opened: [SidebarSelection?] = []
        notifier.open = { opened.append($0) }
        XCTAssertEqual(opened, [.devices])
        notifier.press(nil)
        XCTAssertEqual(opened, [.devices, nil])
    }

    // MARK: Search

    func testAnExcerptStartsShortlyBeforeItsMatch() {
        XCTAssertEqual(ChatFinder.around("a  short\nline", "line"), "a short line")
        XCTAssertEqual(
            ChatFinder.around("The test waits a fixed time and then checks the Café log", "cafe"),
            "…checks the Café log")
        XCTAssertEqual(ChatFinder.around("nothing here", "cafe"), "nothing here")
        XCTAssertEqual(ChatFinder.around("", "cafe"), "")
        let marked = ChatFinder.marked("Café, cafe", " cafe ")
        XCTAssertEqual(marked.runs.filter { $0.backgroundColor != nil }.count, 2)
        XCTAssertEqual(String(marked.characters), "Café, cafe")
    }

    // MARK: Memory

    func testAProjectWithoutANameIsNotCalledDeleted() {
        let memory = MemoryRow(
            id: "m", title: "Tea", text: "Prefers mint tea.", projectId: "p", projectName: nil, source: .you,
            createdMs: 0, changedMs: 0, usedMs: nil, endMs: nil, state: .active, alwaysKnown: false, sensitive: false)
        XCTAssertEqual(MemoryWords.scope(memory), "A project")
    }
}
