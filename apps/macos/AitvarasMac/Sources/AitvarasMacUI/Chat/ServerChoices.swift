import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the user lets a chat do on one server (D42).
enum ServerAnswer: String, CaseIterable {
    case not = "Not"
    case look = "Only look"
    case change = "Look and change"
}

/// What the user chose on a card for servers. Nothing wider than what the
/// agent asked for is chosen by itself.
struct ServerAnswers {
    private var chosen: [String: ServerAnswer] = [:]
    /// "Always in this project".
    var always = false

    subscript(ask: ServerChoiceView) -> ServerAnswer {
        get { chosen[ask.server] ?? (ask.change ? .change : .look) }
        set { chosen[ask.server] = newValue }
    }

    func named(_ asks: [ServerChoiceView], _ answer: ServerAnswer) -> [String] {
        asks.filter { self[$0] == answer }.map(\.server)
    }

    /// Whether the card's Allow would allow anything.
    func any(_ asks: [ServerChoiceView]) -> Bool { asks.contains { self[$0] != .not } }
}

/// What a card for servers sends: the names to only look at, those to change
/// too, and whether the project's chats get it.
typealias AllowServers = @MainActor (_ look: [String], _ change: [String], _ always: Bool) -> Void

extension ServerAskView {
    /// The card's answers (transcript-and-cards.md, "Approval"); nil for one
    /// command there, which has the usual ones.
    @MainActor
    func buttons(
        _ inputs: CardInputs, deny: @escaping @MainActor () -> Void, approve: @escaping @MainActor () -> Void,
        allow: @escaping AllowServers
    ) -> [RowButton]? {
        if let confirm { return confirm.buttons(deny: deny, approve: approve) }
        guard let first = asks.first else { return nil }
        let no = RowButton(title: "Don't allow", kind: .normal, action: deny)
        guard asks.count == 1 else {
            return [
                no,
                RowButton(title: "Allow", kind: .primary) {
                    allow(inputs.servers.named(asks, .look), inputs.servers.named(asks, .change), inputs.servers.always)
                },
            ]
        }
        // The main one is what the agent asked for, never more.
        let look = RowButton(title: ServerAnswer.look.rawValue, kind: first.change ? .normal : .primary) {
            allow([first.server], [], inputs.servers.always)
        }
        let change = RowButton(title: ServerAnswer.change.rawValue, kind: first.change ? .primary : .normal) {
            allow([], [first.server], inputs.servers.always)
        }
        return first.change ? [no, look, change] : [no, change, look]
    }
}

extension ServerConfirmView {
    /// Whose server it is. A changed identity leads to no.
    @MainActor
    func buttons(deny: @escaping @MainActor () -> Void, approve: @escaping @MainActor () -> Void) -> [RowButton] {
        let refuse = RowButton(title: no, kind: warns ? .primary : .normal, action: deny)
        let confirm = RowButton(title: yes, kind: warns ? .normal : .primary, action: approve)
        return warns ? [confirm, refuse] : [refuse, confirm]
    }
}

/// Under the card's words: each of several servers with its answer, and
/// "Always in this project".
struct ServerChoices: View {
    let server: ServerAskView
    @Bindable var inputs: CardInputs

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            if server.asks.count > 1 { ForEach(server.asks, id: \.server, content: row) }
            if server.canAlways {
                Toggle("Always in this project", isOn: $inputs.servers.always)
                    .toggleStyle(.checkbox)
                    .font(.system(size: AitvarasTokens.Text.body))
            }
        }
        .disabled(inputs.sent)
    }

    private func row(_ ask: ServerChoiceView) -> some View {
        HStack(spacing: AitvarasTokens.Space.md) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text(verbatim: RequestContent.visible(ask.server))
                    .font(.system(size: AitvarasTokens.Text.body, weight: AitvarasTokens.FontWeight.medium))
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                Text(verbatim: RequestContent.visible(ask.place))
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Picker(RequestContent.visible(ask.server), selection: $inputs.servers[ask]) {
                ForEach(ServerAnswer.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }
            .labelsHidden()
            .fixedSize()
        }
        .modifier(Well(minHeight: 48, on: false))
    }
}
