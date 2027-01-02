import AitvarasCore
import Foundation
import Observation

/// The message being written in one chat, or for a new chat of one project
/// (chat.md, "Drafts").
@MainActor
@Observable
final class Draft {
    @ObservationIgnored let place: DraftPlace
    var text = "" {
        didSet {
            guard text != oldValue else { return }
            corrected = corrected.following(oldValue, to: text)
            changed(self)
        }
    }
    /// The dictated words in it that were written as terms of the chat.
    private(set) var corrected: [CorrectedTerm] = []
    /// Files on their way into the message.
    var staged: [StagedAttachment] = [] { didSet { if staged != oldValue { changed(self) } } }
    /// Where and on what a new chat's first message goes.
    var pick = NewChatPick() { didSet { if pick != oldValue { changed(self) } } }
    /// The mode chosen for a new chat. Read only through `mode(on:onPi:)`:
    /// what it was chosen for may have changed while the user looked at
    /// something else.
    private var chosenMode: NewChatMode? { didSet { if chosenMode != oldValue { changed(self) } } }
    /// Send is on its way.
    var sending = false
    /// The chat's draft this one went into when its chat started.
    @ObservationIgnored fileprivate var continued: Draft?
    @ObservationIgnored fileprivate var changed: (Draft) -> Void = { _ in }

    init(_ place: DraftPlace) { self.place = place }

    /// Where something that began here belongs now: a file picked or dropped
    /// while the chat started goes into the chat.
    var current: Draft { continued?.current ?? self }

    var hasText: Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    /// The files that can be sent.
    var ready: [String] { staged.compactMap(\.core?.id) }

    /// What is selected in the field, in UTF-16; `nil` before it was used.
    @ObservationIgnored var selected: NSRange?
    /// Where the cursor goes once the field shows what was put in.
    @ObservationIgnored private var caret: Int?

    /// Puts dictated text at the cursor, or over what is selected, with a
    /// space where two words would touch.
    func insert(_ dictated: String, changes: [DictatedTerm] = []) {
        let before = text as NSString
        let end = NSRange(location: before.length, length: 0)
        let place = selected.flatMap { NSMaxRange($0) <= before.length ? $0 : nil } ?? end
        let left = before.substring(to: place.location)
        let right = before.substring(from: NSMaxRange(place))
        var (added, start) = (dictated, place.location)
        if let last = left.last, !last.isWhitespace, !"([{\"„“‚‘".contains(last) { (added, start) = (" " + added, start + 1) }
        if let next = right.first, next.isLetter || next.isNumber { added += " " }
        let after = place.location + (added as NSString).length
        (selected, caret) = (NSRange(location: after, length: 0), after)
        let whole = left + added + right
        let kept = corrected.replacing(place, with: (added as NSString).length, in: whole as NSString)
        text = whole
        corrected = kept + changes.map {
            CorrectedTerm(
                range: NSRange(location: start + Int($0.start), length: Int($0.length)), heard: $0.heard)
        }
    }

    /// Takes over what stood in front of this text in another message.
    fileprivate func takeCorrected(from draft: Draft) { corrected = draft.corrected + corrected }

    /// Where the field puts the cursor when its text was changed from
    /// outside; `nil` is the end.
    func takeCaret() -> Int? {
        defer { caret = nil }
        return caret
    }

    /// Puts `text` in front of what is written, so neither is lost.
    func prepend(_ text: String) {
        guard !text.isEmpty else { return }
        self.text = self.text.isEmpty ? text : text + "\n" + self.text
    }

    /// The mode chosen for a new chat, if it holds for one that starts there.
    func mode(on place: Place, onPi: Bool) -> ModeChoice? {
        chosenMode?.kept(on: place, onPi: onPi)?.choice
    }

    func choose(_ mode: ModeChoice?, on place: Place, onPi: Bool) {
        let before = chosenMode.flatMap { $0.choice.mode == .fullAccess ? $0.before : $0.choice }
        chosenMode = mode.map { NewChatMode(choice: $0, place: place, onPi: onPi, before: before) }
    }

    /// Back to what the user chose before Full access, or to the usual mode.
    /// Where that is Full access itself, ending it still ends it.
    func endFullAccess(usually: ChatMode?, on place: Place, onPi: Bool) {
        // No reviewer reads along on a local model.
        let usual: ModeChoice? = usually == .fullAccess ? .mode(onPi ? .ask : .auto) : nil
        chosenMode = (chosenMode?.before ?? usual).map { NewChatMode(choice: $0, place: place, onPi: onPi) }
    }

    /// The new chat goes there now: a mode that doesn't hold for it is gone for
    /// good, also when the user changes back.
    func settleMode(on place: Place, onPi: Bool) {
        chosenMode = chosenMode?.kept(on: place, onPi: onPi)
    }

    /// What the core keeps of `pick` and the mode; `nil` while nothing is
    /// chosen. Full access goes when the app closes and is chosen again.
    func stored(_ pick: NewChatPick) -> DraftPick? {
        let mode = chosenMode?.choice.mode
        return pick.stored(mode: mode == .fullAccess ? nil : mode)
    }

    /// Something chosen before this arrived counts.
    func restore(_ stored: DraftPick) {
        if pick == NewChatPick() { pick = NewChatPick(stored) }
        // It holds on any device and agent.
        if chosenMode == nil, let mode = stored.mode, mode != .fullAccess { choose(.mode(mode), on: .mac, onPi: false) }
    }

    /// A mode chosen for a new chat stays with what is written. Without that,
    /// the next one starts in the usual mode.
    func forgetUnusedMode() {
        if !hasText, staged.isEmpty { chosenMode = nil }
    }

    /// Sends what is written now. Only when `work` got it through does it
    /// leave this draft, whatever chat is open by then; a refused message
    /// stays, with its files.
    @discardableResult
    func send(_ work: @escaping @MainActor (String, [String]) async -> Bool) -> Task<Void, Never> {
        let (message, attachments) = (text, ready)
        sending = true
        return Task {
            if await work(message, attachments) { sent(message, attachments: attachments) }
            sending = false
        }
    }

    /// What was typed or added meanwhile stays; refused files go.
    func sent(_ message: String, attachments: [String]) {
        if text == message { text = "" }
        staged.removeAll { item in
            switch item.state {
            case .staging: false
            case .refused: true
            case .ready(let view): attachments.contains(view.id)
            }
        }
    }
}

/// The mode the user chose for a new chat, and for what.
struct NewChatMode: Equatable {
    let choice: ModeChoice
    let place: Place
    /// The chat was to run on a local model.
    let onPi: Bool
    /// What the user had chosen before Full access.
    var before: ModeChoice?

    /// Full access goes when the user changes the device, or between a local
    /// model and another agent: only there it keeps the sandbox. Another mode
    /// stays, and the one chosen before Full access comes back, so nobody who
    /// chose Ask ends up in a usual Full access.
    func kept(on place: Place, onPi: Bool) -> NewChatMode? {
        if choice.mode != .fullAccess || (place == self.place && onPi == self.onPi) { return self }
        return before.map { NewChatMode(choice: $0, place: place, onPi: onPi) }
    }
}

/// Every draft on this Mac. The core keeps them; they are saved shortly
/// after each change, on leaving a chat and on quitting.
@MainActor
@Observable
final class Drafts {
    /// The chats with something unsent, for the sidebar's pencil. Changes
    /// only when a chat gets or loses its draft, not on every key.
    private(set) var chats: Set<String> = []
    @ObservationIgnored private var all: [DraftPlace: Draft] = [:]
    @ObservationIgnored private var unsaved: Set<DraftPlace> = []
    /// Whose last save failed.
    @ObservationIgnored private var failed: Set<DraftPlace> = []
    @ObservationIgnored private var timer: Task<Void, Never>?
    /// The last read or write of the core. Each waits for the one before,
    /// so an older text never lands on a newer one.
    @ObservationIgnored private var last: Task<Void, Never>?
    /// What is kept as a draft's pick; more than the user picked where it was
    /// written for a local model as the default.
    @ObservationIgnored var kept: (Draft) -> NewChatPick = { $0.pick }
    @ObservationIgnored var report: (Error) -> Void = { _ in }

    typealias Save = @Sendable (DraftPlace, String, [String], DraftPick?) async throws -> Void
    @ObservationIgnored private let save: Save

    static let saveAfter = Duration.milliseconds(500)

    init(save: @escaping Save) { self.save = save }

    subscript(_ place: DraftPlace) -> Draft {
        if let draft = all[place] { return draft }
        let draft = Draft(place)
        draft.changed = { [weak self] in self?.changed($0) }
        all[place] = draft
        return draft
    }

    /// The draft a file is in: it may have moved while the file was added.
    func holding(_ file: UUID) -> Draft? {
        all.values.first { $0.staged.contains { $0.id == file } }
    }

    /// What is still in `draft` goes on in `place`, whose field the user
    /// sees now, and so does what is added to it later. Its own place
    /// starts afresh.
    func move(_ draft: Draft, to place: DraftPlace) {
        let target = self[place]
        guard target !== draft else { return }
        target.prepend(draft.text)
        target.takeCorrected(from: draft)
        target.staged = draft.staged + target.staged
        draft.text = ""
        draft.staged = []
        draft.continued = target
        all[draft.place] = nil
    }

    /// Reads what was unsent when the app closed. Saves wait for it.
    func load(_ read: @escaping @Sendable () async throws -> [ChatDraft], then done: @escaping () -> Void) {
        last = Task {
            do {
                for stored in try await read() {
                    let draft = self[stored.place]
                    // Something typed before this arrived stays as well.
                    draft.prepend(stored.text)
                    draft.staged = stored.attachments.map {
                        StagedAttachment(name: $0.name, state: .ready($0))
                    } + draft.staged
                    if let pick = stored.pick { draft.restore(pick) }
                }
            } catch {
                report(error)
            }
            done()
        }
    }

    func changed(_ draft: Draft) {
        if case .chat(let id) = draft.place {
            let unsent = draft.hasText || !draft.ready.isEmpty
            if unsent != chats.contains(id) {
                if unsent { chats.insert(id) } else { chats.remove(id) }
            }
        }
        unsaved.insert(draft.place)
        guard timer == nil else { return }
        timer = Task { [weak self] in
            try? await Task.sleep(for: Self.saveAfter)
            guard !Task.isCancelled else { return }
            self?.flush()
        }
    }

    /// Saves what changed now.
    func flush() {
        timer?.cancel()
        timer = nil
        guard !unsaved.isEmpty else { return }
        let changed = unsaved.map { self[$0] }
        unsaved = []
        let before = last
        last = Task {
            await before?.value
            for draft in changed {
                do {
                    try await save(draft.place, draft.text, draft.ready, draft.stored(kept(draft)))
                    failed.remove(draft.place)
                } catch {
                    // Tried again with the next change, and on quitting.
                    unsaved.insert(draft.place)
                    failed.insert(draft.place)
                    report(error)
                }
            }
        }
    }

    /// Saves what `draft` has now. False if that failed; it is tried again
    /// later. What changes meanwhile is saved after it, as always.
    func save(_ draft: Draft) async -> Bool {
        flush()
        await last?.value
        // It moved into its chat meanwhile, which isn't saved yet.
        if draft.current !== draft { return await save(draft.current) }
        return !failed.contains(draft.place)
    }

    /// Returns once everything is saved.
    func close() async {
        flush()
        await last?.value
    }
}
