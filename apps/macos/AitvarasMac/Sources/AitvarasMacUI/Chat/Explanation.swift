import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Asks what a command does (D30); nil when explanations are off there.
typealias AskExplanation = @MainActor () async throws -> String?

/// What a chat can have explained, named by its place: its device looks the
/// command up itself.
enum Explainable: Equatable {
    case card(String)
    case row(UInt64)
}

/// One command's explanation, kept while its row is redrawn.
@MainActor
@Observable
final class Explaining {
    enum State: Equatable {
        case none, running, off
        case done(String)
        case failed(String)
    }

    private(set) var state = State.none

    init(_ state: State = .none) { self.state = state }

    /// Asks once; a failed one can be asked for again. `changed` runs after
    /// every change, for a row whose height follows.
    func start(_ ask: @escaping AskExplanation, changed: @escaping @MainActor () -> Void = {}) {
        switch state {
        case .running, .done, .off: return
        case .none, .failed: state = .running
        }
        changed()
        Task {
            do {
                state = try await ask().map { .done(RequestContent.visible($0)) } ?? .off
            } catch {
                state = .failed(AppSession.describe(error))
            }
            changed()
        }
    }
}

/// How a card gets its explanation.
struct CardExplanation {
    let ask: AskExplanation
    /// The card's height changed.
    var resized: @MainActor () -> Void = {}
}

/// The words of a card's head (design/turns.json, "explains").
struct HeadWords: Equatable {
    /// The largest text; nil while the explanation is on its way.
    var headline: String?
    /// Whose words the headline is.
    var note: String?
    /// The agent's own reason, apart from the headline.
    var said: String?
    /// What Aitvaras knows stands above the headline, which isn't its own.
    var titled = false
    /// It failed: Explain tries again.
    var retries = false

    static let byModel = "Explained by a small model, which can be wrong"
    /// Under the agent's reason: nobody has checked it (D19).
    static let byAgent = "In the agent's words, not checked"
    static let failed = "Couldn't explain this command"
    static let off = "Explanations are off for this agent"
}

extension RequestContent {
    /// Whether `tool` runs a command, as an agent calls it.
    static func runsCommand(_ tool: String) -> Bool {
        shells.contains(tool.lowercased()) || outside.contains(tool)
            || [
                "mcp__aitvaras__run_with_hosts", "mcp__aitvaras__run_with_ports", "mcp__aitvaras__aitvaras_server",
            ].contains(tool)
    }

    /// `state` is nil where nothing explains this request.
    func head(_ state: Explaining.State?, all: Bool = false) -> HeadWords {
        let said = shown(all: all).said
        let apart = said.map { "The agent says, not checked: “\($0)”" }
        var words = said.map { HeadWords(headline: "“\($0)”", note: HeadWords.byAgent, titled: true) }
            ?? HeadWords(headline: title)
        switch command == nil ? nil : state {
        case .none?, .running?: words = HeadWords(said: apart, titled: true)
        case .done(let text)?: words = HeadWords(headline: text, note: HeadWords.byModel, said: apart, titled: true)
        case .failed?: words.retries = true
        case .off?, nil: break
        }
        return words
    }
}

/// Two quiet bars where an explanation will stand.
struct ExplanationBars: View {
    @State private var faint = false
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        let moves = Motion.allowsMovement && !offscreen
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.s) {
            bar.frame(maxWidth: AitvarasTokens.Layout.explanationWidth)
            bar.frame(maxWidth: AitvarasTokens.Layout.explanationWidthShort)
        }
        .padding(.vertical, AitvarasTokens.Space.xs)
        .opacity(faint && moves ? AitvarasTokens.Count.placeholderFaint : 1)
        .animation(
            moves ? .easeInOut(duration: AitvarasTokens.Duration.needsYouBreath / 4).repeatForever() : nil, value: faint)
        .onAppear { faint = true }
        .accessibilityElement()
        .accessibilityLabel("Explaining this command")
    }

    private var bar: some View {
        RoundedRectangle(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous)
            .fill(AitvarasTokens.Color.Fill.secondary)
            .frame(height: AitvarasTokens.Space.md)
    }
}

/// Explain and what comes of it, below a command outside a waiting card.
struct ExplainBlock: View {
    let explaining: Explaining
    let ask: AskExplanation

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
            switch explaining.state {
            case .none: button
            case .running: note("Explaining…")
            case .off: note(HeadWords.off)
            case .done(let text):
                Text(verbatim: text)
                    .font(.system(size: AitvarasTokens.Text.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                    .textSelection(.enabled)
                note(HeadWords.byModel)
            case .failed(let why):
                note(why)
                button
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .animation(.easeOut(duration: AitvarasTokens.Duration.standard), value: explaining.state)
    }

    private var button: some View {
        Button("Explain") { explaining.start(ask) }.buttonStyle(.aitvaras(.plain, size: .sm))
    }

    private func note(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.system(size: AitvarasTokens.Text.footnote))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
    }
}

extension AppSession {
    /// Whether the user has explanations on for `agent` (settings, "Explain
    /// commands"). They sync, so they hold for every device.
    func explains(_ agent: ChatAgent?) -> Bool {
        guard let agent, let row = settings.row(SettingIds.explain + agent.backend) else { return false }
        return SettingJSON.string(row.valueJson) != ExplainChoices.off
    }

    /// What explains a card outside its transcript.
    func explanation(of card: PlacedCard) -> CardExplanation? {
        guard let chat = card.card.chat, explains(find(chat: chat)?.chat.agent), let target = target(card.place)
        else { return nil }
        let id = card.card.id
        return CardExplanation { try await target.explain(.card(card: id)) }
    }

    /// What explains an entry of the activity log of `place`. Its tool says whose
    /// command it was, except for Aitvaras's own tools.
    func explanation(of entry: ActivityRow, on place: Place = .mac) -> AskExplanation? {
        guard entry.command else { return nil }
        let agents: [ChatAgent] = [.claudeCode, .codex, .pi]
        let own = agents.first { entry.tool.hasPrefix($0.backend + ".") }
        guard own.map({ explains($0) }) ?? agents.contains(where: { explains($0) }) else { return nil }
        guard let target = target(place) else { return nil }
        let seq = entry.seq
        return { try await target.explain(.activity(seq: seq)) }
    }
}

/// The menu of "Explain commands" for one agent: off, on, and the models.
enum ExplainChoices {
    static let off = "off"
    static let standard = "default"

    static func options(
        agent: String, value: String, models: [(id: String, name: String)]
    ) -> [(id: String, name: String)] {
        let fixed = [(off, "Off"), (standard, agent == ChatAgent.pi.backend ? "The chat's own model" : "Small model")]
        let known = fixed.map { (id: $0.0, name: $0.1) } + models
        // Picked on another device, which has it.
        return known.contains { $0.id == value } ? known : known + [(id: value, name: value)]
    }
}

extension AppSession {
    /// The models this Mac has for an agent's explanations.
    func explainModels(_ agent: String) -> [(id: String, name: String)] {
        let kind = ChatAgent(kind: agent)
        guard kind == .pi else { return (agentModels(on: .mac)[kind] ?? []).map { ($0.id, $0.name) } }
        return (modelServers(on: .mac) ?? []).flatMap(\.models).filter { $0.unusable == nil && $0.local }
            .map { ($0.choice, $0.id) }
    }
}
