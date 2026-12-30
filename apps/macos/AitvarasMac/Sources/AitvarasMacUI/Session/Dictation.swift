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
        let began: Date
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
    /// Sound is written in order, off the main thread.
    @ObservationIgnored private let writing = DispatchQueue(label: "app.aitvaras.dictation", qos: .userInitiated)
    /// The message each recording is for, which may move into its chat.
    @ObservationIgnored private var messages: [String: Draft] = [:]
    @ObservationIgnored private var sends: [String: Send] = [:]
    /// Texts already put into their message.
    @ObservationIgnored private var placed: Set<String> = []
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
        case text, recording(since: Date), transcribing(id: String)
    }

    /// Without the speech engine in this copy there is no mic.
    var isThere: Bool { view?.model != nil }

    func field(in place: DraftPlace) -> Field {
        if let running, running.place == place, !running.ending { return .recording(since: running.began) }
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
        guard running == nil else { return }
        running = Running(place: draft.place, began: .now)
        (levels, note) = ([], nil)
        guard await microphone.isAllowed() else {
            running = nil
            show(Note(place: draft.place, text: "Aitvaras isn't allowed to use the microphone.", kind: .microphoneSettings))
            return
        }
        // The user left or pressed ✕ while macOS asked.
        guard running != nil else { return }
        do {
            let id = try await core.beginDictation(place: draft.place)
            guard running != nil else { return try await core.discardDictation(id: id) }
            messages[id] = draft
            try await listen(id)
        } catch let problem as MicrophoneProblem {
            await gaveUp(problem)
        } catch {
            running = nil
            report(error)
        }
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
            Task { @MainActor in await self?.gaveUp(problem) }
        }
        // Ended while the microphone started.
        if running?.id != id { await microphone.stop() }
    }

    private func heard(_ more: [Float], in id: String) {
        guard running?.id == id else { return }
        levels = (levels + more).suffix(Self.mostLevels)
    }

    /// Ends the recording. Its text goes into the message, and with `send`
    /// the message goes out.
    func stop(send: Send? = nil) {
        guard var ending = running, !ending.ending else { return }
        // Nothing was recorded yet.
        guard let id = ending.id else { return running = nil }
        ending.ending = true
        running = ending
        sends[id] = send
        Task {
            await microphone.stop()
            await written()
            await run { try await core.finishDictation(id: id, send: send != nil) }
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
            Task {
                await microphone.stop()
                await written()
                discard(id)
            }
        }
    }

    func discard(_ id: String) {
        forget(id)
        Task { await run { try await core.discardDictation(id: id) } }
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

    /// The app quits: what was said stays with the core.
    func close() async {
        guard running != nil else { return }
        running = nil
        await microphone.stop()
        await written()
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
        for one in new.recordings {
            guard case .text(let text, let send) = one.stage, placed.insert(one.id).inserted else { continue }
            let draft = messages[one.id]?.current ?? drafts[one.place]
            let work = send ? sends[one.id] : nil
            if text.isEmpty {
                show(Note(place: draft.place, text: "Nothing was said."))
            } else {
                draft.insert(text)
                if let work { draft.send(work) }
            }
            discard(one.id)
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

    private func gaveUp(_ problem: MicrophoneProblem) async {
        guard let ended = running, !ended.ending else { return }
        running = nil
        let text = switch problem {
        case .notAllowed: "Aitvaras isn't allowed to use the microphone."
        case .missing: "No microphone found."
        case .silent: "The microphone delivers no sound."
        }
        show(Note(place: ended.place, text: text))
        guard let id = ended.id else { return }
        await written()
        await run { try await core.interruptDictation(id: id) }
    }

    /// The sound can't be saved. What there is stays.
    private func broke(_ id: String, _ error: Error) {
        guard running?.id == id, running?.ending == false else { return }
        running = nil
        report(error)
        Task {
            await microphone.stop()
            await run { try await core.interruptDictation(id: id) }
        }
    }

    private func forget(_ id: String) {
        messages[id] = nil
        sends[id] = nil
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
