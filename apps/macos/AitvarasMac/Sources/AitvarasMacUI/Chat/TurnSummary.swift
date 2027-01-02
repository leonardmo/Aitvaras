import AitvarasCore
import AitvarasTokens
import SwiftUI

private typealias Tokens = AitvarasTokens

/// The box that ends a turn, below its answer (activity-panel.md, "The box"):
/// the agent's own two or three sentences, and what Aitvaras knows from the calls. Its
/// height is what it says, measured by the list.
struct TurnSummary: View {
    let model: TurnPanelModel
    private var activity: TurnActivity { model.activity }

    /// Lines per kind of fact; the details have the rest.
    static let mostLines = 4

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            head
            if model.saysMore {
                VStack(alignment: .leading, spacing: Tokens.Space.sm) {
                    if let text = model.narration {
                        SaidText(blocks: activity.said, plain: text)
                            .textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if !facts.isEmpty {
                        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
                            // Each line has its fact: by its place, a line still shown would look into a list that is shorter by now.
                            ForEach(Array(facts.enumerated()), id: \.offset) { FactLine(fact: $0.element) }
                        }
                        .font(.system(size: Tokens.Text.footnote))
                    }
                }
                .padding(.horizontal, Tokens.Space.md)
                .padding(.bottom, Tokens.Space.md)
            }
        }
        .font(.system(size: Tokens.Text.body))
        .foregroundStyle(Tokens.Color.Text.primary)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background {
            shape.fill(Self.tint(activity).color)
        }
        .clipShape(shape)
        .background { shape.fill(Tokens.Color.Surface.card).tokenShadow(Tokens.Shadow.card) }
        .overlay { shape.strokeBorder(Tokens.Color.Line.separator, lineWidth: 0.5).allowsHitTesting(false) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Self.tint(activity) == .amber ? "In short, something is open" : "In short")
    }

    /// Green, amber when something is open or waits for the user, or neutral
    /// for a turn that didn't finish.
    enum Tint: String {
        case green, amber, neutral

        var color: SwiftUI.Color {
            switch self {
            case .green: Tokens.Color.State.finishedTint
            case .amber: Tokens.Color.State.needsYouCard
            case .neutral: Tokens.Color.Surface.cardWell
            }
        }
    }

    static func tint(_ activity: TurnActivity) -> Tint {
        activity.phase == .finished ? (activity.open ? .amber : .green) : .neutral
    }

    private var shape: RoundedRectangle { RoundedRectangle(cornerRadius: Tokens.Radius.lg, style: .circular) }
    private var facts: [Fact] { Self.facts(activity) }

    private var head: some View {
        HStack(spacing: Tokens.Space.sm) {
            StateDot(state: Self.tint(activity) == .amber ? .needsYou : activity.phase.dot)
            Text(model.title(at: model.clock())).fontWeight(Tokens.FontWeight.semibold)
            Spacer(minLength: Tokens.Space.sm)
            Text(meta)
                .monospacedDigit()
                .foregroundStyle(Tokens.Color.Text.secondary)
            if let offer = model.reviewOffer, let start = model.startReview {
                ReviewButton(offer: offer, starting: model.reviewing, start: start)
                    .padding(.trailing, model.hasDetails ? 0 : -Tokens.Space.xs)
            }
            if model.hasDetails { DetailsButton(model: model).padding(.trailing, -Tokens.Space.xs) }
        }
        .lineLimit(1)
        .font(.system(size: Tokens.Text.footnote))
        .padding(.horizontal, Tokens.Space.md)
        .frame(height: TurnPanelModel.pillHeight)
    }

    /// "7 commands  1:44"
    var meta: String {
        var parts: [String] = []
        if activity.commands > 0 { parts.append(Self.count(Int(activity.commands), "command")) }
        if let time = model.elapsed(at: model.clock()) { parts.append(time) }
        return parts.joined(separator: "  ")
    }

    static func count(_ number: Int, _ what: String) -> String { "\(number) \(what)\(number == 1 ? "" : "s")" }

    // MARK: Facts

    struct Fact: Equatable {
        enum Kind: Equatable { case files, file(preview: Bool), passed, failed, unknown, alert, warned, open, memory }
        var kind: Kind
        var text: String
        var added: UInt32?
        var removed: UInt32?
    }

    static func facts(_ activity: TurnActivity) -> [Fact] {
        files(activity) + checks(activity) + alerts(activity) + warned(activity) + open(activity) + memories(activity)
    }

    private static func files(_ activity: TurnActivity) -> [Fact] {
        let changes = activity.changes
        // A chat whose files are on another device names none to preview.
        let here = Set(activity.entries.flatMap(\.files))
        var lines: [Fact] = []
        if changes.count > 1 {
            var total = Fact(kind: .files, text: "\(max(changes.count, Int(activity.files))) files changed")
            // A sum only when every part of it is known.
            if changes.count >= Int(activity.files), changes.allSatisfy({ $0.added != nil && $0.removed != nil }) {
                total.added = changes.compactMap(\.added).reduce(0, +)
                total.removed = changes.compactMap(\.removed).reduce(0, +)
            }
            lines.append(total)
        }
        let shown = changes.count > mostLines ? changes.prefix(mostLines - 1) : changes[...]
        lines += shown.map {
            Fact(kind: .file(preview: here.contains($0.path)), text: $0.path, added: $0.added, removed: $0.removed)
        }
        if changes.count > shown.count {
            lines.append(Fact(kind: .file(preview: false), text: "and \(max(changes.count, Int(activity.files)) - shown.count) more"))
        }
        return lines
    }

    /// Failed checks first: they are what the user must not miss.
    private static func checks(_ activity: TurnActivity) -> [Fact] {
        func line(_ check: CheckResult) -> Fact {
            switch check.passed {
            case true?: Fact(kind: .passed, text: "\(check.command): passed")
            case false?: Fact(kind: .failed, text: "\(check.command): failed")
            case nil: Fact(kind: .unknown, text: "\(check.command): ran, result not known")
            }
        }
        let sorted = activity.checks.filter { $0.passed == false } + activity.checks.filter { $0.passed != false }
        return cut(sorted.map(line), Fact(kind: .unknown, text: "checks"))
    }

    private static func alerts(_ activity: TurnActivity) -> [Fact] {
        cut(activity.alerts.map { Fact(kind: .alert, text: $0) }, Fact(kind: .alert, text: "need a look"))
    }

    /// Allowed by the user, so counted in one quiet line; which ones is in the details.
    private static func warned(_ activity: TurnActivity) -> [Fact] {
        activity.warned.map { [Fact(kind: .warned, text: $0)] } ?? []
    }

    private static func open(_ activity: TurnActivity) -> [Fact] {
        cut(activity.steps.filter { $0.state != .done }.map { Fact(kind: .open, text: "Not done: \($0.text)") },
            Fact(kind: .open, text: "steps not done"))
    }

    private static func memories(_ activity: TurnActivity) -> [Fact] {
        guard activity.memories > 0 else { return [] }
        let what = activity.memories == 1 ? "1 memory changed" : "\(activity.memories) memories changed"
        return [Fact(kind: .memory, text: what)]
    }

    private static func cut(_ lines: [Fact], _ rest: Fact) -> [Fact] {
        guard lines.count > mostLines else { return lines }
        var more = rest
        more.text = "\(lines.count - mostLines + 1) more \(rest.text)"
        return lines.prefix(mostLines - 1) + [more]
    }
}

/// Shows the turn's rows above the panel, and hides them again.
struct DetailsButton: View {
    let model: TurnPanelModel

    var body: some View {
        Button("Details", action: model.toggleDetails)
            .buttonStyle(.aitvaras(model.detailsOpen ? .secondary : .plain, size: .sm))
            .help(model.detailsOpen ? "Hide the details" : "Show every step of this turn")
            .accessibilityAddTraits(model.detailsOpen ? .isSelected : [])
    }
}

/// Another agent looks at what the chat changed (chat.md, "Review with fresh
/// eyes"). The click is the user's yes.
private struct ReviewButton: View {
    let offer: ReviewOffer
    let starting: OneAtATime
    let start: @MainActor () async -> Void

    var body: some View {
        Button("Review") { starting.run(start) }
            .buttonStyle(.aitvaras(.plain, size: .sm))
            .disabled(offer.blocked != nil || starting.busy)
            .help(offer.blocked ?? "Another agent looks for mistakes in the changes, without changing anything")
    }
}

private struct FactLine: View {
    let fact: TurnSummary.Fact

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Tokens.Space.sm) {
            Group {
                if let symbol { Image(systemName: symbol).foregroundStyle(color) } else { Text(verbatim: "") }
            }
            .frame(width: Tokens.Icon.frameSm)
            .accessibilityHidden(true)
            HStack(alignment: .firstTextBaseline, spacing: Tokens.Space.s) {
                if case .file(preview: true) = fact.kind {
                    FileTarget(path: fact.text)
                } else {
                    Text(verbatim: RequestContent.visible(fact.text))
                        .foregroundStyle(isQuiet ? Tokens.Color.Text.secondary : fact.kind == .alert ? Tokens.Color.Risk.text : Tokens.Color.Text.primary)
                        .truncationMode(.middle)
                        .lineLimit(fact.kind == .alert || fact.kind == .warned ? 3 : 1)
                        .fixedSize(horizontal: false, vertical: true)
                        .help(RequestContent.visible(fact.text))
                }
                if let added = fact.added, let removed = fact.removed {
                    Text("+\(added)").foregroundStyle(Tokens.Color.State.finished).fixedSize()
                        .accessibilityLabel("\(added) lines added")
                    Text("−\(removed)").foregroundStyle(Tokens.Color.State.failed).fixedSize()
                        .accessibilityLabel("\(removed) lines removed")
                }
            }
            .lineLimit(1)
            .monospacedDigit()
        }
        .accessibilityElement(children: .combine)
    }

    private var isQuiet: Bool { fact.kind == .unknown || fact.kind == .file(preview: false) || fact.kind == .warned || fact.kind == .memory }

    private var symbol: String? {
        switch fact.kind {
        case .files: "pencil"
        case .file: "doc.text"
        case .passed: "checkmark.circle"
        case .failed: "xmark.circle"
        case .unknown: "questionmark.circle"
        case .alert, .warned: "exclamationmark.shield"
        case .open: "circle"
        case .memory: "lightbulb"
        }
    }

    private var color: SwiftUI.Color {
        switch fact.kind {
        case .passed: Tokens.Color.State.finished
        case .failed: Tokens.Color.State.failed
        case .alert: Tokens.Color.Risk.text
        default: Tokens.Color.Text.secondary
        }
    }
}

extension TurnPhase {
    var dot: DotState {
        switch self {
        case .working: .running
        case .waiting: .needsYou
        case .finished: .finished
        case .stopped: .stopped
        case .failed: .failed
        }
    }
}
