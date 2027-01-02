import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Calls through Aitvaras's tools the Auto reviewer judges now (D33),
/// pinned above the composer: the agent's own row for them is the CLI's,
/// so the wait gets its name here, with the time so far.
struct ReviewStrip: View {
    let reviews: [ToolReviewView]

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            ForEach(Array(reviews.enumerated()), id: \.offset) { _, review in
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Image(systemName: "eye")
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        Text(verbatim: Self.ticking(review).text(at: context.date))
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .monospacedDigit()
                    }
                }
                .font(.caption)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .accessibilityElement(children: .combine)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Reviewing")
    }

    /// "Reviewing Save a memory · quick check", counting up from its start.
    static func ticking(_ review: ToolReviewView) -> QuietLine.Ticking {
        let stage = switch review.reviewing.stage {
        case .quick: "quick check"
        case .reasoned: "taking a closer look"
        }
        return QuietLine.Ticking(
            words: "Reviewing \(review.title), \(stage)",
            since: Date(timeIntervalSince1970: Double(review.reviewing.startedMs) / 1000))
    }
}

/// Servers the chat's agent started that run now (D31), above the composer:
/// they go on after the turn, and the user can stop each.
struct ServerStrip: View {
    let servers: [ServerView]
    let stop: (UInt64) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            ForEach(servers, id: \.id) { server in
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Image(systemName: "server.rack")
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                    Text(verbatim: server.title)
                        .lineLimit(1)
                        .layoutPriority(1)
                    Text(verbatim: server.command)
                        .monospaced()
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        Text(verbatim: Self.time(server, at: context.date))
                            .monospacedDigit()
                            .fixedSize()
                    }
                    Button("Stop") { stop(server.id) }
                        .buttonStyle(.plain)
                        .foregroundStyle(AitvarasTokens.Color.Text.link)
                        .accessibilityLabel("Stop \(server.title)")
                }
                .font(.caption)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Running servers")
    }

    static func time(_ server: ServerView, at date: Date) -> String {
        TurnPanelModel.minutes(date.timeIntervalSince(
            Date(timeIntervalSince1970: Double(server.startedMs) / 1000)))
    }
}

/// The messages this Mac keeps for the open chat, where no composer shows
/// its queue: their text is nowhere else, and they can be deleted.
struct KeptMessages: View {
    let session: AppSession
    var archived = false
    @State private var edit = QueueEdit()

    var body: some View {
        let kept = session.openChat?.transcript.state.live.queue.filter { $0.waitingOn != nil } ?? []
        if !kept.isEmpty {
            QueueStrip(session: session, queue: kept, archived: archived, edit: edit)
        }
    }
}

/// Messages the agent doesn't have yet, pinned above the composer (chat.md,
/// "A message into the running turn" and "Queue"). They go out in order; each
/// can be sent in between, interrupt the turn, be edited or deleted while it waits. Editing holds it and everything behind it.
/// The hold is a lease in the core: the editor renews it while it is open
/// and gives it back when it goes away (#463).
/// After a stop or failure the queue waits for the user, and says so.
struct QueueStrip: View {
    let session: AppSession
    let queue: [QueuedMessage]
    var paused = false
    /// The handover card that is up: everything here waits for its answer.
    var card: HandoverCardView?
    /// A turn runs: each message waits for its end.
    var working = false
    /// The chat is archived: its device takes no messages until it isn't.
    var archived = false
    /// The edit of one of them. The composer owns it, because this strip
    /// goes away with the last queued message.
    let edit: QueueEdit
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            if paused, !working {
                Label(Self.pausedText, systemImage: "pause.circle")
                    .font(.caption)
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            ForEach(queue, id: \.id) { message in
                row(message)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Queued messages")
        .task(id: edit.id) {
            guard edit.id != nil else { return }
            while true {
                do { try await Task.sleep(for: QueueEdit.renewEvery) } catch { return }
                // Not into a Save or Cancel on its way.
                if busy { continue }
                await edit.renew()
            }
        }
    }

    static let pausedText = "Paused. Send one now, or send a message to go on."

    @ViewBuilder
    private func row(_ message: QueuedMessage) -> some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Image(systemName: message.intoTurn ? "arrow.turn.down.right" : "clock")
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            if edit.id == message.id {
                TextField("Message", text: Bindable(edit).draft)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { save(message) }
                Button("Save") { save(message) }
                    .disabled(edit.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button("Cancel") { act(.releaseQueued(id: message.id)) { edit.finish(message.id) } }
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    Text(message.text.split(whereSeparator: \.isNewline).first.map(String.init) ?? "")
                        .foregroundStyle(AitvarasTokens.Color.Text.primary)
                    if let note = message.note(
                        working: working, paused: paused, card: card, archived: archived,
                        blocked: session.blockedDevices.contains { $0.name == message.waitingOn }) {
                        Text(verbatim: note)
                            .font(.caption)
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    }
                }
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
                ForEach(message.ways(working: working, card: card), id: \.self) { way in
                    Button(way.rawValue) { act(way.action(message.id)) }
                        .buttonStyle(.aitvaras(.secondary, size: .sm))
                        .help(way.help)
                        .fixedSize()
                }
                if message.waitingOn == nil {
                    Button {
                        guard let chat = session.openChat else { return }
                        act(.holdQueued(id: message.id)) {
                            edit.begin(id: message.id, text: message.text, chat: chat.id) { action in
                                try await chat.target.turn(chat: chat.id, action: action)
                            }
                        }
                    } label: {
                        Label("Edit", systemImage: "pencil")
                    }
                    .disabled(edit.id != nil)
                }
                Button { act(.deleteQueued(id: message.id)) } label: {
                    Label("Delete", systemImage: "xmark")
                }
            }
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.borderless)
        .font(.system(size: AitvarasTokens.Text.footnote))
        .disabled(busy)
        .padding(.horizontal, AitvarasTokens.Space.sm)
        .padding(.vertical, AitvarasTokens.Space.xs)
        .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
    }

    private func save(_ message: QueuedMessage) {
        edit.saveSent()
        busy = true
        let chat = edit.chat
        Task {
            if await session.turn(.saveQueued(id: message.id, text: edit.draft)) {
                edit.finish(message.id)
            } else {
                // The message or the editor is gone meanwhile: what was typed stays.
                session.keepTyped(edit.saveFailed(message.id), in: chat)
            }
            busy = false
        }
    }

    private func act(_ action: TurnAction, then done: @escaping () -> Void = {}) {
        busy = true
        Task {
            if await session.turn(action) { done() }
            busy = false
        }
    }
}

/// How a waiting message goes out before its time (composer.md, "Sending
/// during a turn").
enum WaitingWay: String {
    case inBetween = "Send in between"
    case interrupt = "Interrupt now"
    case now = "Send now"

    func action(_ id: String) -> TurnAction {
        self == .inBetween ? .sendQueuedIntoTurn(id: id) : .sendQueuedNow(id: id)
    }

    var help: String {
        switch self {
        case .inBetween: "The agent reads it after its current step, without stopping"
        case .interrupt: "Stop the running turn and send this message"
        case .now: "Send this message now"
        }
    }
}

/// The cases are in design/turns.json, "waiting".
extension QueuedMessage {
    func note(
        working: Bool, paused: Bool = false, card: HandoverCardView? = nil, archived: Bool = false, blocked: Bool = false
    ) -> String? {
        // It can't reach this chat any more.
        if undelivered { return "Not delivered: \(undeliveredWhy ?? "the project was deleted")" }
        if let waitingOn {
            // Kept on this Mac while the chat's device is offline or doesn't
            // allow this Mac: only Delete works until then.
            return archived ? "Queued until you unarchive this chat"
                : blocked ? "Queued until you allow this Mac on \(waitingOn)" : "Queued, delivers when \(waitingOn) is online"
        }
        if held { return "Editing" }
        if working, let card { return card.summarizing ? "Sends when the summary is written" : "Waits for your answer" }
        if intoTurn { return "Waiting for the agent's next step" }
        return !working ? nil : paused ? "Paused until you send it" : "Sends when the turn is done"
    }

    func ways(working: Bool, card: HandoverCardView? = nil) -> [WaitingWay] {
        if waitingOn != nil || undelivered || held { return [] }
        if !working { return [.now] }
        if card != nil { return [] }
        return fitsTurn ? [.inBetween, .interrupt] : [.interrupt]
    }
}

/// The edit of a queued message (chat.md, "Queue"). The core holds the
/// message on a lease of a minute: the editor renews it while it is open
/// and gives it back when it goes away (#463).
@MainActor
@Observable
final class QueueEdit {
    /// The message being edited.
    private(set) var id: String?
    var draft = ""
    /// The message as it was when the edit began.
    @ObservationIgnored private var original = ""
    /// The chat it is in: the open chat can change under the editor.
    @ObservationIgnored private(set) var chat: String?
    /// A Save is on its way. Its answer decides what happens to the text.
    @ObservationIgnored private var saving = false
    /// What the composer showed last.
    @ObservationIgnored private var shown: Shown?
    /// An edit that went away while its Save was on its way, and what was
    /// typed in it.
    @ObservationIgnored private var unanswered: (id: String, typed: String?)?
    @ObservationIgnored private var send: @MainActor (TurnAction) async throws -> Void = { _ in }

    /// Well inside the core's lease of a minute.
    static let renewEvery = Duration.seconds(20)

    /// What the composer shows: the open chat and its queue.
    struct Shown: Equatable {
        let chat: String?
        let queue: [String]
    }

    /// The core holds the message: the editor opens. `send` does an action
    /// in the message's chat.
    func begin(
        id: String, text: String, chat: String, send: @escaping @MainActor (TurnAction) async throws -> Void
    ) {
        self.id = id
        self.chat = chat
        self.send = send
        draft = text
        original = text
        saving = false
        shown = nil
    }

    func saveSent() { saving = true }

    /// The Save of `message` didn't arrive or was refused. The editor stays
    /// open; returns what was typed if the message or the editor is gone
    /// meanwhile.
    func saveFailed(_ message: String) -> String? {
        if let left = unanswered, left.id == message {
            unanswered = nil
            return left.typed
        }
        guard id == message else { return nil }
        saving = false
        return shown.flatMap { changed(chat: $0.chat, queue: $0.queue) }
    }

    /// Save or Cancel of `message` went through. An answer that comes
    /// after another edit began doesn't end that one.
    func finish(_ message: String) {
        if unanswered?.id == message { unanswered = nil }
        guard id == message else { return }
        id = nil
        saving = false
    }

    /// A renewal that fails is tried again: Save says what's wrong.
    func renew() async {
        guard let id else { return }
        try? await send(.holdQueued(id: id))
    }

    /// The open chat or its queue changed. Returns what was typed when the
    /// message left the queue under the editor (sent or deleted from
    /// elsewhere, or its lease ended while this Mac slept): it belongs
    /// into the message field. In another chat the edit is given back.
    func changed(chat open: String?, queue: [String]) -> String? {
        shown = Shown(chat: open, queue: queue)
        guard let id else { return nil }
        guard open == chat else { return abandon() }
        // A Save on its way may be what took the message out of the queue.
        guard !queue.contains(id), !saving else { return nil }
        self.id = nil
        return typed
    }

    /// The editor went away without Save or Cancel (another chat or page,
    /// or the chat's device dropped off and its copy opened): the message
    /// waits as it was. Returns what was typed, for the message field.
    /// While a Save is on its way its answer decides that.
    func abandon() -> String? {
        guard let id else { return nil }
        self.id = nil
        let send = send
        Task { try? await send(.releaseQueued(id: id)) }
        guard saving else { return typed }
        saving = false
        unanswered = (id, typed)
        return nil
    }

    /// What was typed, if it differs from the message.
    private var typed: String? {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty || draft == original ? nil : draft
    }
}

/// One action at a time: while one is under way, `busy` is true and
/// another is dropped (a double click on a card's button, #441).
@MainActor
@Observable
final class OneAtATime {
    private(set) var busy = false

    func run(_ work: @escaping @MainActor () async -> Void) {
        guard !busy else { return }
        busy = true
        Task {
            await work()
            busy = false
        }
    }
}

/// What the last stopped turn offers (chat.md, "Stopped turns", "Usage
/// limits"). Each click is one journaled attempt in the core, so a second
/// click never sends twice.
struct StopRow: View {
    let session: AppSession
    let chat: OpenChat
    let stop: StopActions
    /// Opens the Move sheet for a server.
    let moveTo: (Place) -> Void
    @State private var busy = false

    /// A paired server the chat could move to, the better answer to a limit.
    private var server: Place? {
        session.moveTargets(from: chat.place).first { $0 != .mac }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: stop.usageLimit == nil ? "pause.circle.fill" : "hourglass")
                    .font(.system(size: AitvarasTokens.Icon.glyph))
                    .foregroundStyle(AitvarasTokens.Color.State.stopped)
                    .accessibilityHidden(true)
                if let limit = stop.usageLimit {
                    Text(Self.limitTitle(limit, reason: stop.reason))
                        .font(.aitvaras(.footnote, weight: .semibold))
                        .foregroundStyle(AitvarasTokens.Color.Text.primary)
                } else {
                    Text(stop.reason.isEmpty ? "Stopped by you" : stop.reason)
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                Spacer(minLength: 0)
                if let limit = stop.usageLimit {
                    // DS37: moving on is the better answer, so it comes first.
                    if let server {
                        Button("Move to \(session.name(of: server))") { moveTo(server) }
                    }
                    if !limit.continueWith.isEmpty {
                        Menu("Continue With") {
                            ForEach(limit.continueWith, id: \.self) { agent in
                                Button(agent.title) {
                                    act(.continueWith(afterSeq: stop.afterSeq, agent: agent))
                                }
                            }
                        }
                        .menuStyle(.button)
                        .fixedSize()
                        .help("Another agent catches up and goes on")
                    }
                } else {
                    if stop.canRetry {
                        Button("Retry") { act(.retry(afterSeq: stop.afterSeq)) }
                            .help("Send your last message again")
                    }
                    Button("Continue") { act(.continue(afterSeq: stop.afterSeq)) }
                        .help("Go on where it stopped")
                }
            }
            if let limit = stop.usageLimit {
                HStack(spacing: AitvarasTokens.Space.lg) {
                    Toggle("Continue Then", isOn: Binding(get: { limit.autoContinue }, set: { act(.autoContinue(on: $0)) }))
                        .disabled(limit.continuesAtMs == nil && !limit.autoContinue)
                    if chat.place == .mac {
                        Toggle(
                            "Keep This Mac Awake Until Then",
                            isOn: Binding(get: { limit.keepAwake }, set: { act(.keepAwake(on: $0)) })
                        )
                        .disabled(!limit.autoContinue)
                        .help("Stops idle sleep. A sleeping Mac stays asleep.")
                    }
                }
                .toggleStyle(.aitvaras)
            }
        }
        .buttonStyle(.aitvaras(.plain, size: .sm))
        .controlSize(.small)
        .font(.aitvaras(.footnote))
        .disabled(busy)
        .padding(.vertical, AitvarasTokens.Space.s)
        .overlay(alignment: .top) { DashedLine() }
        .overlay(alignment: .bottom) { DashedLine() }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(stop.usageLimit == nil ? "Stopped turn" : "Usage limit")
    }

    /// "5-hour limit reached. It resets at 20:01.", with the day when that
    /// isn't today. The cases are in design/turns.json, "limits".
    static func limitTitle(
        _ limit: UsageLimitOptions, reason: String, now: Date = .now,
        calendar: Calendar = .autoupdatingCurrent, locale: Locale = .autoupdatingCurrent
    ) -> String {
        let reached = reason.isEmpty ? "Usage limit reached" : reason
        guard let ms = limit.continuesAtMs else { return "\(reached). It isn't known when it resets." }
        let at = Date(timeIntervalSince1970: TimeInterval(ms) / 1000)
        var style = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone)
        let time = at.formatted(style.hour().minute())
        if calendar.isDate(at, inSameDayAs: now) { return "\(reached). It resets at \(time)." }
        style = style.weekday(.wide).day().month(.wide)
        return "\(reached). It resets on \(at.formatted(style)) at \(time)."
    }

    private func act(_ action: TurnAction) {
        busy = true
        Task {
            await session.turn(action)
            busy = false
        }
    }
}

private struct DashedLine: View {
    var body: some View {
        Path { path in
            path.move(to: CGPoint(x: 0, y: 0.5))
            path.addLine(to: CGPoint(x: 10_000, y: 0.5))
        }
        .stroke(AitvarasTokens.Color.Line.border, style: StrokeStyle(lineWidth: 1, dash: [3, 3]))
        .frame(height: 1)
        .clipped()
        .accessibilityHidden(true)
    }
}

extension ChatAgent {
    var title: String {
        switch self {
        case .claudeCode: "Claude Code"
        case .codex: "Codex"
        case .pi: "Pi"
        }
    }
}

/// What starts a chat by itself next, or that nothing does (composer.md,
/// "Starts by itself"). The core decides which.
extension NextStart {
    func text(now: Date, calendar: Calendar = .current, locale: Locale = .current) -> String {
        switch self {
        case .wakeUp(let dueMs):
            let due = Date(timeIntervalSince1970: Double(dueMs) / 1000)
            // Due, and it waits for the chat.
            guard due > now else { return "Continues by itself soon" }
            return "Continues by itself \(UsageReading.when(due, at: "at", now: now, calendar: calendar, locale: locale))"
        case .subchats(1): return "Waiting for a subchat"
        case .subchats(let count): return "Waiting for \(count) subchats"
        case .never: return "This chat doesn't start by itself."
        }
    }
}

struct NextStartRow: View {
    let start: NextStart
    let now: Date
    let resume: () -> Void
    let stop: () -> Void

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Text(start.text(now: now))
                .font(.system(size: AitvarasTokens.Text.footnote))
                .monospacedDigit()
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            if start == .never {
                Button("Resume", action: resume)
                    .buttonStyle(.aitvaras(.plain, size: .sm))
                    .help("Let this chat start by itself again")
            } else {
                Button("Don't Continue", action: stop)
                    .buttonStyle(.aitvaras(.plain, size: .sm))
                    .help("This chat starts only when you resume it or send a message")
            }
        }
    }
}

/// A switch to another agent waits for the next message (#282;
/// composer.md, "Catch-up"): one quiet line, no buttons.
struct CatchUpLine: View {
    let handover: HandoverView

    var body: some View {
        Text(Self.text(handover))
            .font(.system(size: AitvarasTokens.Text.footnote))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityLabel(Self.text(handover))
    }

    /// "Codex catches up on 212 messages (about 80k tokens) with your
    /// next message, more than it takes at once".
    static func text(_ handover: HandoverView) -> String {
        let messages = handover.messages == 1 ? "1 message" : "\(handover.messages) messages"
        let line = "\(handover.to.title) catches up on \(messages) (about \(tokens(handover.tokens)) tokens) "
            + "with your next message"
        return handover.overBudget ? line + ", more than it takes at once" : line
    }

    /// "80k", "900".
    static func tokens(_ count: UInt64) -> String {
        count >= 1000 ? "\((count + 500) / 1000)k" : "\(count)"
    }
}

/// The handover is over the new agent's budget: the message waits for the
/// user's choice (transcript-and-cards.md, "Catch-up over budget").
struct HandoverCard: View {
    let handover: HandoverView
    let card: HandoverCardView
    let answer: (HandoverChoice) async -> Void
    @State private var inputs = CardInputs()

    var body: some View {
        AskCard(content: Self.content(handover, card) { choice in Task { await answer(choice) } }, inputs: inputs)
            // Another state of the card is another question.
            .onChange(of: card) { inputs = CardInputs() }
    }

    static func content(
        _ handover: HandoverView, _ card: HandoverCardView, answer: @escaping @MainActor (HandoverChoice) -> Void
    ) -> CardContent {
        let from = handover.from.title
        let writing = card.summarizing ? "\(from) is writing the summary…" : nil
        let note = writing ?? card.failed.map { "The summary didn't arrive: \($0)" } ?? card.summarizeBlocked
            ?? "Shorten keeps the first and the newest messages. Or \(from) writes a summary first."
        func button(_ title: String, _ kind: RowButton.Kind, _ choice: HandoverChoice, blocked: String? = nil) -> RowButton {
            RowButton(title: title, kind: kind, action: { answer(choice) }, blocked: writing ?? blocked)
        }
        return CardContent(
            symbol: "arrow.triangle.swap", title: "Catch-up over budget", subtitle: title(handover),
            tone: .needsYou, body: .note(note),
            buttons: [button("Cancel", .plain, .cancel), button("Shorten", .normal, .shorten)]
                + (handover.everything ? [button("Send everything", .normal, .everything)] : [])
                + [button("Summarize with \(from)", .primary, .summarize, blocked: card.summarizeBlocked)])
    }

    /// "Codex hasn't seen 212 messages (about 80k tokens), more than the
    /// 50k it takes at once."
    static func title(_ handover: HandoverView) -> String {
        let messages = handover.messages == 1 ? "1 message" : "\(handover.messages) messages"
        return "\(handover.to.title) hasn't seen \(messages) (about \(CatchUpLine.tokens(handover.tokens)) tokens), "
            + "more than the \(CatchUpLine.tokens(handover.budget)) it takes at once."
    }
}
