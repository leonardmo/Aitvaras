import AitvarasCore
import Foundation
import Observation

/// What dictation needs of the core.
protocol DictationCore: Sendable {
    func beginDictation(place: DraftPlace) async throws -> String
    func appendDictation(id: String, sound: Data) throws -> Bool
    func finishDictation(id: String, send: Bool) async throws
    func interruptDictation(id: String) async throws
    func retryDictation(id: String) async throws
    func discardDictation(id: String) async throws
    func downloadSpeechModel() async throws
    func pauseSpeechModel() async throws
    func removeSpeechModel() async throws
}

extension AitvarasCore: DictationCore {}

/// Dictation in the composers (composer.md, "Dictation"). The core has the
/// recordings and turns them into text; this listens to the microphone and
/// puts the text where it belongs.
@MainActor
@Observable
final class Dictation {
    /// Sends one message, prepared when the user pressed Send: another chat
    /// may be open by the time its text is there.
    typealias Send = @MainActor (String, [String]) async -> Bool

    /// The recording that runs.
    struct Running: Equatable {
        let place: DraftPlace
        /// When the microphone began to listen; `nil` while macOS asks for it
        /// or it starts.
        var began: Date?
        /// Which press began it: another may have come while macOS asked.
        let press = UUID()
        /// `nil` until the core and the microphone are ready.
        var id: String?
        /// The last of it is being saved.
        var ending = false
    }

    /// One quiet line, for the composer it is about.
    struct Note: Equatable {
        enum Kind: Equatable { case plain, microphoneSettings }
        let place: DraftPlace
        let text: String
        var kind = Kind.plain
    }

    private(set) var view: DictationView?
    private(set) var running: Running?
    /// How loud it was, the latest last.
    private(set) var levels: [Float] = []
    private(set) var note: Note?
    /// The composer that asks whether to download the model.
    var asksToDownload: DraftPlace?

    @ObservationIgnored private let core: any DictationCore
    @ObservationIgnored private let microphone: any Microphone
    @ObservationIgnored private let drafts: Drafts
    @ObservationIgnored var report: (Error) -> Void = { _ in }
    /// Sound came in: the user is speaking into this Mac.
    @ObservationIgnored var speaks: () -> Void = {}
    /// Sound is written in order, off the main thread.
    @ObservationIgnored private let writing = DispatchQueue(label: "app.aitvaras.dictation", qos: .userInitiated)
    /// The message each recording is for, which may move into its chat.
    @ObservationIgnored private var messages: [String: Draft] = [:]
    @ObservationIgnored private var sends: [String: Send] = [:]
    /// Texts already put into their message.
    @ObservationIgnored private var placed: Set<String> = []
    /// Stopped, but the core hasn't said yet what becomes of them.
    private var stopped: Set<String> = []
    /// The last start or end of a recording. Each waits for the one before,
    /// so an end never stops the microphone of the next recording.
    @ObservationIgnored private var turn: Task<Void, Never>?
    /// The last text on its way into the saved drafts.
    @ObservationIgnored private var saving: Task<Void, Never>?
    /// The last recording on its way out.
    @ObservationIgnored private var discarding: Task<Void, Never>?
    @ObservationIgnored private var closed = false
    @ObservationIgnored private var hiding: Task<Void, Never>?

    static let noteStays = Duration.seconds(4)
    static let mostLevels = 400

    init(core: any DictationCore, microphone: any Microphone, drafts: Drafts) {
        (self.core, self.microphone, self.drafts) = (core, microphone, drafts)
    }

    /// The core's recordings aren't for Time Machine. Before the first one, so
    /// none is ever copied.
    nonisolated static func keepOutOfBackups(_ state: URL) {
        var folder = state.appendingPathComponent("dictation", isDirectory: true)
        try? FileManager.default.createDirectory(
            at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? folder.setResourceValues(values)
    }

    // MARK: What a composer shows

    enum Field: Equatable {
        case text, recording(since: Date?), transcribing(id: String)
    }

    /// Without the speech engine in this copy there is no mic.
    var isThere: Bool { view?.model != nil }

    func field(in place: DraftPlace) -> Field {
        if let running, running.place == place, !running.ending { return .recording(since: running.began) }
        // Between the stop and the core's word: the message isn't whole yet.
        if let id = stopped.first(where: { messages[$0]?.current.place == place }) { return .transcribing(id: id) }
        for one in recordings(for: place) {
            if case .transcribing = one.stage { return .transcribing(id: one.id) }
        }
        return .text
    }

    /// The oldest recording that isn't text.
    func failed(in place: DraftPlace) -> (id: String, problem: DictationProblem, seconds: UInt64)? {
        for one in recordings(for: place) {
            if case .failed(let problem) = one.stage { return (one.id, problem, one.seconds) }
        }
        return nil
    }

    private func recordings(for place: DraftPlace) -> [DictationRecording] {
        // A chat that started meanwhile has taken its message with it.
        (view?.recordings ?? []).filter { (messages[$0.id]?.current.place ?? $0.place) == place }
    }

    // MARK: What the user does

    /// The mic, or ⇧⌘D.
    func press(in draft: Draft) {
        if let running {
            if running.place == draft.place { stop() }
            return
        }
        guard case .text = field(in: draft.place) else { return }
        switch view?.model?.state {
        case .ready: Task { await start(in: draft) }
        case .missing: asksToDownload = draft.place
        case .paused: download()
        case .downloading, nil: break
        }
    }

    func start(in draft: Draft) async {
        guard running == nil, !closed else { return }
        let new = Running(place: draft.place)
        running = new
        (levels, note) = ([], nil)
        await inTurn { await self.begin(new.press, in: draft) }.value
    }

    private func begin(_ press: UUID, in draft: Draft) async {
        // The user left, pressed ✕ or began again while this waited, macOS
        // asked or the core began.
        var goesOn: Bool { running?.press == press }
        guard goesOn else { return }
        let allowed = await microphone.isAllowed()
        guard goesOn else { return }
        guard allowed else {
            running = nil
            show(Note(place: draft.place, text: "Aitvaras isn't allowed to use the microphone.", kind: .microphoneSettings))
            return
        }
        do {
            let id = try await core.beginDictation(place: draft.place)
            guard goesOn else { return try await core.discardDictation(id: id) }
            messages[id] = draft
            try await listen(id)
        } catch let problem as MicrophoneProblem {
            if goesOn { gaveUp(problem) }
        } catch {
            if goesOn { running = nil }
            report(error)
        }
    }

    /// Runs `work` once every start and end before it is through.
    @discardableResult
    private func inTurn(_ work: @escaping @MainActor () async -> Void) -> Task<Void, Never> {
        let before = turn
        let task = Task {
            await before?.value
            await work()
        }
        turn = task
        return task
    }

    private func listen(_ id: String) async throws {
        running?.id = id
        let (core, writing) = (core, writing)
        try await microphone.start { [weak self] data, levels in
            writing.async {
                do {
                    let goesOn = try core.appendDictation(id: id, sound: data)
                    Task { @MainActor in
                        self?.heard(levels, in: id)
                        if !goesOn { self?.stop() }
                    }
                } catch {
                    Task { @MainActor in self?.broke(id, error) }
                }
            }
        } ended: { [weak self] problem in
            Task { @MainActor in
                if self?.running?.id == id { self?.gaveUp(problem) }
            }
        }
        // Ended while the microphone started.
        guard running?.id == id else { return await microphone.stop() }
        running?.began = .now
    }

    private func heard(_ more: [Float], in id: String) {
        guard running?.id == id else { return }
        speaks()
        levels = (levels + more).suffix(Self.mostLevels)
    }

    /// Ends the recording. Its text goes into the message, and with `send`
    /// the message goes out.
    func stop(send: Send? = nil) {
        guard var ending = running, !ending.ending else { return }
        // Nothing was recorded yet: Send sends what is written.
        guard let id = ending.id else {
            running = nil
            let draft = drafts[ending.place].current
            if let send, draft.hasText || !draft.ready.isEmpty { draft.send(send) }
            return
        }
        ending.ending = true
        running = ending
        sends[id] = send
        stopped.insert(id)
        inTurn { [self] in
            await microphone.stop()
            await written()
            // Unless the user pressed ✕ meanwhile.
            if messages[id] != nil {
                do {
                    try await core.finishDictation(id: id, send: send != nil)
                } catch {
                    stopped.remove(id)
                    report(error)
                }
            }
            if running?.id == id { running = nil }
        }
    }

    /// The ✕, while it records or becomes text.
    func discard(in place: DraftPlace) {
        switch field(in: place) {
        case .text: break
        case .transcribing(let id): discard(id)
        case .recording:
            let id = running?.id
            running = nil
            guard let id else { return }
            forget(id)
            inTurn { [self] in
                await microphone.stop()
                await written()
                await run { try await core.discardDictation(id: id) }
            }
        }
    }

    func discard(_ id: String) {
        forget(id)
        let work: @MainActor () async -> Void = { [self] in
            await run { try await core.discardDictation(id: id) }
        }
        // Its last sound is still being saved.
        guard running?.id != id else {
            inTurn(work)
            return
        }
        let before = discarding
        discarding = Task {
            await before?.value
            await work()
        }
    }

    func retry(_ id: String) { Task { await run { try await core.retryDictation(id: id) } } }

    func download() { Task { await run { try await core.downloadSpeechModel() } } }
    func pauseDownload() { Task { await run { try await core.pauseSpeechModel() } } }
    func removeModel() { Task { await run { try await core.removeSpeechModel() } } }

    /// The composer on screen now. Nobody is recorded where they don't see
    /// it.
    func shows(_ place: DraftPlace?) {
        shownPlace = place
        if let running, running.place != place { stop() }
    }

    /// The app quits: what was said stays with the core. A text that comes
    /// now stays there too, and its recording can be tried again.
    func close() async {
        closed = true
        if running != nil {
            running = nil
            await microphone.stop()
            await written()
        }
        // What the user discarded goes. Not while macOS still asks for the
        // microphone: that can take as long as it wants.
        var over = turn == nil
        Task {
            await turn?.value
            over = true
        }
        for _ in 0..<40 where !over { try? await Task.sleep(for: .milliseconds(50)) }
        await saving?.value
        await discarding?.value
    }

    // MARK: What comes back

    func apply(_ new: DictationView) {
        let had = view?.model?.state
        view = new
        if new.model?.state == .ready, let had, had != .ready, let place = shownPlace {
            show(Note(place: place, text: "You can dictate now."))
        }
        let ids = Set(new.recordings.map(\.id))
        placed.formIntersection(ids)
        for one in new.recordings where one.stage != .recording { stopped.remove(one.id) }
        guard !closed else { return }
        for one in new.recordings {
            guard case .text(let text, let changes, let send) = one.stage, placed.insert(one.id).inserted else { continue }
            let draft = messages[one.id]?.current ?? drafts[one.place]
            let work = send ? sends[one.id] : nil
            if text.isEmpty {
                show(Note(place: draft.place, text: "Nothing was said."))
                discard(one.id)
                continue
            }
            draft.insert(text, changes: changes)
            // The sound goes once its text can't be lost any more.
            let before = saving
            saving = Task {
                await before?.value
                if await drafts.save(draft) { discard(one.id) }
            }
            if let work { draft.send(work) }
        }
    }

    /// The composer on screen, for news that aren't about one message.
    @ObservationIgnored private var shownPlace: DraftPlace?

    private func show(_ note: Note) {
        self.note = note
        hiding?.cancel()
        // One with a button waits for the next recording.
        guard note.kind == .plain else { return }
        hiding = Task { [weak self] in
            try? await Task.sleep(for: Self.noteStays)
            if !Task.isCancelled { self?.note = nil }
        }
    }

    private func gaveUp(_ problem: MicrophoneProblem) {
        guard let ended = running, !ended.ending else { return }
        running = nil
        let text = switch problem {
        case .notAllowed: "Aitvaras isn't allowed to use the microphone."
        case .missing: "No microphone found."
        case .silent: "The microphone delivers no sound."
        }
        show(Note(place: ended.place, text: text))
        guard let id = ended.id else { return }
        inTurn { [self] in
            await written()
            await run { try await core.interruptDictation(id: id) }
        }
    }

    /// The sound can't be saved. What there is stays.
    private func broke(_ id: String, _ error: Error) {
        guard running?.id == id, running?.ending == false else { return }
        running = nil
        report(error)
        inTurn { [self] in
            await microphone.stop()
            await run { try await core.interruptDictation(id: id) }
        }
    }

    private func forget(_ id: String) {
        messages[id] = nil
        sends[id] = nil
        stopped.remove(id)
    }

    /// Returns once everything heard so far is with the core.
    private func written() async {
        await withCheckedContinuation { done in writing.async { done.resume() } }
    }

    private func run(_ work: () async throws -> Void) async {
        do { try await work() } catch { report(error) }
    }
}

/// Hands the core's view to the main actor, in order. Only the newest
/// counts: each has everything.
final class DictationFeed: DictationListener {
    private let stream: AsyncStream<DictationView>.Continuation

    init(_ apply: @escaping @MainActor (DictationView) -> Void) {
        let (values, stream) = AsyncStream<DictationView>.makeStream(bufferingPolicy: .bufferingNewest(1))
        self.stream = stream
        Task { @MainActor in
            for await view in values { apply(view) }
        }
    }

    deinit { stream.finish() }

    func onDictation(view: DictationView) { stream.yield(view) }
}
