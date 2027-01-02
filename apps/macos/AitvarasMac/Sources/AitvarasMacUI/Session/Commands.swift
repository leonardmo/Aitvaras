import AitvarasCore
import Foundation
import Observation

/// A command in an agent's answer that the user can run.
struct SuggestedCommand: Hashable {
    let chat: String
    let seq: UInt64
    let command: String

    init(chat: String, seq: UInt64, command: String) {
        self.chat = chat
        self.seq = seq
        self.command = command
    }

    init(_ row: CommandRow) { self.init(chat: row.chat, seq: row.seq, command: row.command) }
}

/// The part of the core that runs commands; tests bring their own.
protocol CommandRunner: Sendable {
    func runCommand(click: RunCommand) async throws -> CommandStart
    func stopCommand(runId: String) async throws -> CommandStop
    func forgetCommand(runId: String) throws
    func sendCommandOutput(runId: String) async throws
    func resizeCommand(runId: String, columns: UInt16, rows: UInt16) throws
    func typeIntoCommand(runId: String, input: TerminalInput) throws
    func subscribeCommandOutput(runId: String, listener: any TerminalListener) throws -> ScreenSubscription
}

extension AitvarasCore: CommandRunner {}
extension RemoteCore: CommandRunner {}

/// The commands the user runs on one device, this Mac or a paired one
/// (D43), and the panel each of its chats shows (terminal-panel.md). Only a press of the user calls `press`,
/// `confirm` and `runAgain`; nothing that arrives does.
@MainActor
@Observable
final class Commands {
    enum Panel: Equatable {
        /// The user has to see the whole command before it runs.
        case asks(SuggestedCommand, warnings: [String], folder: String)
        case failed(SuggestedCommand, reason: String)
        case run(String)
    }

    /// A press this soon after the panel changed under the pointer is the
    /// end of a double click, or was meant for the button before.
    static let guardTime: Duration = .milliseconds(500)

    private(set) var rows: [CommandRow] = []
    private(set) var panels: [String: Panel] = [:]
    /// Just started: its terminal gets the keyboard.
    @ObservationIgnored private var fresh: String?
    /// The panel's size in characters, for the next command's start.
    @ObservationIgnored private var size: (columns: UInt16, rows: UInt16) = (80, 24)
    @ObservationIgnored private var starting: Set<SuggestedCommand> = []
    /// The runs whose output is on its way to the chat.
    @ObservationIgnored private var sending: Set<String> = []
    @ObservationIgnored private var changed: [String: ContinuousClock.Instant] = [:]
    /// Commands that ended and whose panel showed it.
    private var seen: Set<String> = []
    /// Stops that wait until the device can be reached again.
    private var waits: Set<String> = []
    /// The paired device they run on; none on this Mac.
    private(set) var device: String?
    /// Off while that device can't be reached: what runs there goes on.
    private(set) var reachable = true
    @ObservationIgnored private let core: any CommandRunner
    @ObservationIgnored private let report: @MainActor (Error) -> Void
    /// Tests move it.
    @ObservationIgnored var now: @MainActor () -> ContinuousClock.Instant = { .now }

    init(core: any CommandRunner, device: String? = nil, report: @escaping @MainActor (Error) -> Void) {
        self.core = core
        self.device = device
        self.report = report
    }

    /// The paired device's name and connection now.
    func follow(device: String, reach: DeviceReach) {
        if self.device != device { self.device = device }
        let reachable = reach != .offline
        if self.reachable != reachable { self.reachable = reachable }
        // It ended what this Mac started there, and says nothing more.
        guard reach == .notAllowed, !rows.isEmpty else { return }
        let running = rows.filter(\.running)
        show([])
        for row in running where panels[row.chat] != nil {
            panels[row.chat] = .failed(SuggestedCommand(row), reason: "\(device) doesn't let this Mac use it any more.")
        }
    }

    // MARK: What there is

    func show(_ rows: [CommandRow]) {
        let before = Dictionary(uniqueKeysWithValues: self.rows.map { ($0.id, $0) })
        self.rows = rows
        let known = Set(rows.map(\.id))
        for (chat, panel) in panels {
            if case .failed(let suggested, _) = panel, let started = started(suggested, unknownTo: Set(before.keys)) {
                // Only the answer to the click got lost.
                set(.run(started.id), in: chat)
            }
            guard case .run(let id) = panel else { continue }
            if !known.contains(id), let gone = before[id] {
                // Its chat is gone, it made room for newer ones, or it was
                // closed on another device. When this one last heard of it, it
                // still ran: it may have finished meanwhile.
                let unknown = gone.running ? device : nil
                panels[chat] = unknown.map {
                    .failed(SuggestedCommand(gone), reason: "It's unknown how this ended: Aitvaras on \($0) quit, or the terminal was closed on another device.")
                }
                changed[chat] = now()
            } else if let row = row(id), !row.running {
                if before[id]?.running == true { changed[chat] = now() }
                seen.insert(id)
            }
        }
        seen.formIntersection(known)
        // It got the Stop, also when that didn't end it.
        waits = waits.filter { row($0).map { $0.running && $0.state != .stopping && $0.state != .cantStop } ?? false }
    }

    func row(_ id: String) -> CommandRow? { rows.first { $0.id == id } }

    /// The commands of a chat, the newest first.
    func rows(of chat: String) -> [CommandRow] { rows.filter { $0.chat == chat }.reversed() }

    var running: [CommandRow] { rows.filter(\.running) }

    func running(in chat: String) -> CommandRow? { rows.last { $0.chat == chat && $0.running } }

    /// The question before quitting, while something still runs.
    var quitQuestion: String? {
        let count = running.count
        return count == 0 ? nil : count == 1 ? "Quit and stop 1 command?" : "Quit and stop \(count) commands?"
    }

    enum Button {
        case run
        /// It runs, or ended without the user having seen that.
        case show
        case again
    }

    func title(for suggested: SuggestedCommand) -> String {
        switch button(for: suggested) {
        case .run: "Run on \(device ?? "this Mac")"
        case .show: "Show"
        case .again: "Run Again"
        }
    }

    /// What the panel's head and foot say about a command.
    func head(_ row: CommandRow) -> TerminalHead {
        guard let device, row.running else { return TerminalHead(row.state) }
        if waits.contains(row.id) { return .waits(for: device) }
        return reachable ? TerminalHead(row.state) : .away(device)
    }

    func button(for suggested: SuggestedCommand) -> Button {
        guard let row = latest(suggested) else { return .run }
        return row.running || !seen.contains(row.id) ? .show : .again
    }

    /// The command that a click started although no answer came.
    private func started(_ suggested: SuggestedCommand, unknownTo known: Set<String>) -> CommandRow? {
        latest(suggested).flatMap { known.contains($0.id) ? nil : $0 }
    }

    private func latest(_ suggested: SuggestedCommand) -> CommandRow? {
        rows.last { SuggestedCommand($0) == suggested }
    }

    // MARK: What the user presses

    /// The button on the code block.
    func press(_ suggested: SuggestedCommand) {
        if button(for: suggested) == .show, let row = latest(suggested) {
            open(row)
        } else if settled(suggested.chat) {
            // A quick command can be over before a double click is.
            start(suggested, confirmed: false)
        }
    }

    /// Run in the panel, below the whole command.
    func confirm(in chat: String) {
        guard case .asks(let suggested, _, _) = panels[chat], settled(chat) else { return }
        start(suggested, confirmed: true)
    }

    func runAgain(in chat: String) {
        guard settled(chat) else { return }
        switch panels[chat] {
        case .run(let id):
            guard let row = row(id), !row.running else { return }
            start(SuggestedCommand(row), confirmed: false)
        case .failed(let suggested, _): start(suggested, confirmed: false)
        case .asks, nil: break
        }
    }

    private func settled(_ chat: String) -> Bool {
        changed[chat].map { now() - $0 >= Self.guardTime } ?? true
    }

    private func start(_ suggested: SuggestedCommand, confirmed: Bool) {
        // One press starts it once, however fast the next one comes.
        guard starting.insert(suggested).inserted else { return }
        let click = RunCommand(
            chat: suggested.chat, seq: suggested.seq, command: suggested.command, click: UUID().uuidString,
            confirmed: confirmed, columns: size.columns, rows: size.rows)
        let known = Set(rows.map(\.id))
        Task {
            defer { starting.remove(suggested) }
            do {
                switch try await core.runCommand(click: click) {
                case .runs(let run):
                    fresh = run
                    set(.run(run), in: suggested.chat)
                case .asks(let warnings, let folder):
                    set(.asks(suggested, warnings: warnings, folder: folder), in: suggested.chat)
                }
            } catch {
                let row = started(suggested, unknownTo: known)
                set(
                    row.map { .run($0.id) } ?? .failed(suggested, reason: AppSession.describe(error)),
                    in: suggested.chat)
            }
        }
    }

    private func set(_ panel: Panel?, in chat: String) {
        panels[chat] = panel
        changed[chat] = now()
        if case .run(let id) = panel, row(id)?.running == false { seen.insert(id) }
    }

    func open(_ row: CommandRow) { set(.run(row.id), in: row.chat) }

    /// Hides the panel. What runs goes on; what ended is forgotten.
    func close(_ chat: String) {
        set(nil, in: chat)
        for row in rows(of: chat) where !row.running && seen.contains(row.id) {
            try? core.forgetCommand(runId: row.id)
        }
    }

    /// Not by the end of a double click on Run, which was in the same place.
    func stop(_ row: CommandRow) {
        guard settled(row.chat) else { return }
        Task {
            do {
                if try await core.stopCommand(runId: row.id) == .waits { waits.insert(row.id) }
            } catch {
                report(error)
            }
        }
    }

    /// The output stays here until this press. One meant for Stop, which was
    /// in the same place, sends nothing.
    func send(_ row: CommandRow, sent: @escaping @MainActor () -> Void) {
        // One press sends it once, however fast the next one comes.
        guard settled(row.chat), sending.insert(row.id).inserted else { return }
        Task {
            defer { sending.remove(row.id) }
            do {
                try await core.sendCommandOutput(runId: row.id)
                sent()
            } catch {
                report(error)
            }
        }
    }

    private func attempt(
        _ action: @escaping @Sendable (any CommandRunner) async throws -> Void,
        then done: @escaping @MainActor () -> Void = {}
    ) {
        Task {
            do {
                try await action(core)
                done()
            } catch {
                report(error)
            }
        }
    }

    // MARK: The terminal

    /// True once after the user started it.
    func takeFocus(_ run: String) -> Bool {
        guard fresh == run else { return false }
        fresh = nil
        return true
    }

    func output(of run: String) -> TerminalOutput? {
        let output = TerminalOutput()
        do {
            let feed = PatchFeed<TerminalPatch> { [weak output] in output?.apply($0) }
            output.subscription = try core.subscribeCommandOutput(runId: run, listener: feed)
            return output
        } catch {
            // It was forgotten just now; its row goes too.
            return nil
        }
    }

    func type(_ input: TerminalInput, into run: String) {
        // Nothing typed is kept for later: it could arrive at another prompt.
        guard reachable, row(run)?.running != false else { return }
        do { try core.typeIntoCommand(runId: run, input: input) } catch { report(error) }
    }

    func resize(_ run: String, columns: UInt16, rows: UInt16) {
        size = (columns, rows)
        guard row(run)?.running != false else { return }
        try? core.resizeCommand(runId: run, columns: columns, rows: rows)
    }
}
