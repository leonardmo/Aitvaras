import AitvarasCore
import AppKit
import Foundation
import Observation

/// Cards of other chats over the open one (transcript-and-cards.md, "From any
/// chat"). The core decides which one is on top and which answers count.
@MainActor
@Observable
final class WaitingModel {
    private(set) var view = WaitingView(bar: nil, number: 0, shown: nil)
    /// The card just went: a click still meant for it must not reach the chat
    /// behind, where Allow or Run may be in the same place.
    private(set) var rests = false
    static let rest = Duration.milliseconds(800)
    /// Every chat with a card, on each device.
    let chats = Subchats(parent: nil)
    @ObservationIgnored private let desk = CardDesk()
    @ObservationIgnored private var look: Task<Void, Never>?
    @ObservationIgnored private var resting: Task<Void, Never>?

    /// What the cards and the number come from.
    struct Source: Equatable {
        var places: [WaitingPlace]
        var open: String?
        /// How many devices wait for a yes that the user can give here.
        var devices: UInt32 = 0
    }

    /// What the user entered in a card, also while it is put away or skipped.
    @ObservationIgnored private var entered: [String: CardInputs] = [:]

    func inputs(for card: SubchatCard) -> CardInputs {
        if let kept = entered[card.identity] { return kept }
        let new = CardInputs()
        entered[card.identity] = new
        return new
    }

    func update(_ source: Source) {
        if !entered.isEmpty {
            // A device that is away keeps its cards, so theirs stay too.
            let waiting = Set(source.places.flatMap { place in
                let at: Place = place.device.map { .device($0) } ?? .mac
                return SubchatCard.waiting(in: place.chats.map { PlacedSubchat(place: at, row: $0) }).map(\.identity)
            })
            entered = entered.filter { waiting.contains($0.key) }
        }
        show(desk.update(places: source.places, openChat: source.open, devices: source.devices))
    }
    func open() { show(desk.open()) }
    func close() { show(desk.putAway()) }
    func next() { show(desk.next()) }

    /// Puts an open card away. False: there was none.
    func escape() -> Bool {
        guard view.shown != nil else { return false }
        close()
        return true
    }

    /// Whether an answer to the card that appeared as `turn` counts.
    func takesAnswer(_ turn: UInt64) -> Bool {
        defer { show(desk.view()) }
        return desk.answer(turn: turn)
    }

    private func show(_ now: WaitingView) {
        if view.shown != nil, now.shown == nil {
            rests = true
            resting?.cancel()
            resting = Task { [weak self] in
                try? await Task.sleep(for: Self.rest)
                if !Task.isCancelled { self?.rests = false }
            }
        }
        if now != view { view = now }
        look?.cancel()
        look = nil
        guard let wait = now.shown?.lookInMs else { return }
        look = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(wait))
            if !Task.isCancelled, let self { show(desk.view()) }
        }
    }
}

extension AppSession {
    /// Keeps the cards over the open chat and the number on the icon up to
    /// date, also while no window draws, until the session closes.
    func followWaiting() {
        guard !isClosed else { return }
        let source = withObservationTracking { waitingSource } onChange: { [weak self] in
            Task { @MainActor in self?.followWaiting() }
        }
        waiting.update(source)
        let number = waiting.view.number
        NSApp?.dockTile.badgeLabel = number == 0 ? nil : "\(number)"
    }

    var waitingSource: WaitingModel.Source {
        let approvals = Dictionary(grouping: allApprovals, by: \.place)
        let places = ([.mac] + devices.map { .device($0.id) }).map { place in
            WaitingPlace(
                device: place.deviceId, name: nameInSentence(of: place), canAnswer: !isAway(place),
                chats: waiting.chats.rows(on: place),
                approvals: approvals[place, default: []].map(\.card.id))
        }
        // A copy has no cards of its own.
        return WaitingModel.Source(
            places: places, open: openChat.flatMap { $0.isMirror ? nil : $0.id },
            devices: UInt32(devicesToLetIn.count + accessAsks.count))
    }
}

extension SubchatCard {
    /// The same while the card changes, so what the user entered stays, as in
    /// the card's own chat.
    var identity: String { "\(subchat.place.deviceId ?? "") \(id)" }

    /// The card on top, as the box that a subchat's card is in takes it.
    init(_ shown: WaitingShown) {
        let place: Place = shown.device.map { .device($0) } ?? .mac
        let from = PlacedSubchat(
            place: place,
            row: SubchatRow(chat: shown.chat, step: "", urgency: 0, sinceMs: nil, cards: [], approvals: [], proposals: []))
        self = switch shown.card {
        case .row(let row): .row(from, row)
        case .approval(let card): .approval(from, card)
        case .proposal(let proposal): .proposal(from, proposal)
        }
    }
}
