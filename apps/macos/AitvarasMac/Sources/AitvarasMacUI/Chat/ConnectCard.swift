import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Where connecting one hosted MCP server stands: the same steps on a chat's
/// card and in Settings.
enum ConnectStep: Equatable {
    /// Waits for the user's Connect.
    case ask
    case connecting
    /// Its sign-in page isn't ready yet.
    case signIn(again: Bool)
    /// The page is ready. It opens only on a tap (D13).
    case open(host: String, url: String)
    /// It has no browser sign-in: one key per header.
    case keys([String])
    case failed(String)
    /// The browser sign-in belongs to the device the chat runs on.
    case elsewhere
    case connected([String])

    /// The step of a sign-in on this Mac.
    init(_ signIn: McpSignIn?) {
        switch signIn?.status {
        case nil, .needed: self = .signIn(again: false)
        case .again: self = .signIn(again: true)
        case .waiting:
            if let host = signIn?.host, let url = signIn?.url {
                self = .open(host: host, url: url)
            } else {
                self = .connecting
            }
        case .failed: self = .failed(signIn?.problem ?? "The sign-in didn't work.")
        case .signedIn: self = .connecting
        }
    }

    /// The step of a proposal's server.
    init(_ server: ProposalServerView, signIn: McpSignIn?, here: Bool) {
        if server.status == "enabled" {
            self = .connected(server.tools.map(\.tool))
        } else if !server.keys.isEmpty {
            self = .keys(server.keys)
        } else if server.needsSignIn {
            self = here ? ConnectStep(signIn) : .elsewhere
        } else if server.status == "failed" {
            self = .failed("The server didn't answer as expected.")
        } else {
            self = .connecting
        }
    }

    func title(_ name: String) -> String {
        switch self {
        case .ask: "Connect \(name)?"
        case .connecting: "Connecting \(name)…"
        case .signIn(again: true): "Sign in to \(name) again"
        case .signIn, .open, .elsewhere: "Sign in to \(name)"
        case .keys: "\(name) needs a key"
        case .failed: "\(name) isn't connected"
        case .connected: "\(name) is connected"
        }
    }

    var tone: CardContent.Tone {
        switch self {
        case .connecting, .connected: .quiet
        default: .needsYou
        }
    }
}

/// What a card's buttons do.
struct ConnectActions {
    var connect: () -> Void = {}
    var signIn: () -> Void = {}
    var openPage: (String) -> Void = { _ in }
    var enterKeys: ([String: String]) -> Void = { _ in }
    var retry: () -> Void = {}
    /// Not now, or stops the sign-in that runs. Without it there is no
    /// such button.
    var cancel: (() -> Void)?
}

/// The one card that connects a hosted server (settings-and-proposals.md,
/// "Connecting a hosted MCP server").
struct ConnectCard: View {
    let name: String
    let address: String
    /// For which projects, and on which devices.
    let place: String
    var warning: String?
    /// Header values the agent chose, such as an account's name.
    var headers: [String] = []
    let step: ConnectStep
    var device = "the other device"
    var error: String?
    var busy = false
    /// "1 of 3" when others wait too.
    var count: String?
    let actions: ConnectActions

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: AitvarasTokens.Space.md) {
                tile
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: step.title(name))
                        .font(.system(size: AitvarasTokens.Text.title3, weight: AitvarasTokens.FontWeight.semibold))
                        .accessibilityAddTraits(.isHeader)
                    Text(verbatim: place)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                if let count { WaitingCount(text: count) }
            }
            .padding(.vertical, 14)
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                if step == .ask { well }
                ConnectSteps(name: name, address: address, step: step, device: device, error: error, busy: busy, actions: actions)
            }
            .padding(.bottom, 14)
        }
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .background { CardSurface(tone: step.tone) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(step.tone == .quiet ? step.title(name) : "Needs you: \(step.title(name))")
    }

    private var tile: some View {
        let waits = step.tone != .quiet
        let fill = waits
            ? AnyShapeStyle(LinearGradient(
                gradient: AitvarasTokens.Gradient.needsYou, startPoint: .topLeading, endPoint: .bottomTrailing))
            : AnyShapeStyle(AitvarasTokens.Color.Fill.secondary)
        return Image(systemName: "network")
            .font(.system(size: 17))
            .foregroundStyle(waits ? AitvarasTokens.Palette.Neutral.ink : AitvarasTokens.Color.Text.primary)
            .frame(width: 36, height: 36)
            .background(fill, in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
            .accessibilityHidden(true)
    }

    /// The whole address, wrapped rather than cut: it says who gets the data.
    private var well: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            Text(verbatim: address)
                .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                .textSelection(.enabled)
            if !headers.isEmpty {
                Text("Sent with every request:")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                ForEach(headers, id: \.self) { header in
                    Text(verbatim: header)
                        .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                        .textSelection(.enabled)
                }
            }
            if let warning {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Risk.text)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(AitvarasTokens.Space.md)
        .background(
            AitvarasTokens.Color.Surface.cardWell,
            in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
    }
}

/// The current step and its buttons.
struct ConnectSteps: View {
    let name: String
    /// The server's, or empty where the card above shows it.
    var address = ""
    let step: ConnectStep
    var device = "the other device"
    var error: String?
    var busy = false
    let actions: ConnectActions
    @State private var keys: [String: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            details
            if let error { problem(error) }
            foot.disabled(busy)
        }
        .onChange(of: step) { keys = [:] }
    }

    @ViewBuilder private var details: some View {
        switch step {
        case .ask, .connecting:
            EmptyView()
        case .signIn(let again):
            note(again ? "The sign-in ended. Until you sign in again, its tools don't work." : "It opens in your browser.")
        case .open(let host, _):
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                Text(verbatim: host)
                    .font(.system(size: AitvarasTokens.Text.title2, weight: .semibold))
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                note(Self.advice(address))
            }
        case .elsewhere:
            note("Sign in with Aitvaras on \(device): Settings, MCP servers.")
        case .keys(let headers):
            note("It has no browser sign-in. The key stays in this device's secret store; the agent never sees it.")
            ForEach(headers, id: \.self) { header in
                SecureField(headers.count == 1 ? "Key" : header, text: Binding(
                    get: { keys[header, default: ""] }, set: { keys[header] = $0 }))
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(save)
            }
        case .failed(let reason):
            problem(Self.sentence(reason))
        case .connected(let tools):
            note(tools.isEmpty ? "It has no tools." : "\(tools.count) \(tools.count == 1 ? "tool" : "tools"): \(Self.list(tools))")
        }
    }

    /// Who asks for the sign-in: a server can name any well-known site, and
    /// what the user allows there goes to the server.
    static func advice(_ address: String) -> String {
        guard let url = URL(string: address), let host = url.host() else {
            return "This site opens in your browser. Sign in there, then come back."
        }
        let server = url.port.map { "\(host):\($0)" } ?? host
        return "This site opens in your browser. \(server) can use what you allow there."
    }

    /// The core's problems are clauses, which also stand inside errors.
    static func sentence(_ text: String) -> String {
        let text = text.prefix(1).uppercased() + text.dropFirst()
        return text.hasSuffix(".") ? text : text + "."
    }

    /// Tool names come from the server: a few, each on a short leash.
    static func list(_ tools: [String]) -> String {
        let shown = tools.prefix(8).map { $0.count > 40 ? $0.prefix(40) + "…" : $0 }.joined(separator: ", ")
        return tools.count > 8 ? "\(shown) and \(tools.count - 8) more" : shown
    }

    @ViewBuilder private var foot: some View {
        switch step {
        case .connected, .elsewhere:
            EmptyView()
        case .connecting:
            HStack(spacing: AitvarasTokens.Space.sm) {
                ProgressView().controlSize(.small)
                Spacer(minLength: 0)
                Button("Try Again", action: actions.retry).buttonStyle(.aitvaras(.plain))
            }
        case .ask:
            buttons("Not Now") { Button("Connect", action: actions.connect).buttonStyle(.aitvaras(.primary)) }
        case .signIn(let again):
            buttons("Not Now") {
                Button(again ? "Sign In Again" : "Sign In", action: actions.signIn).buttonStyle(.aitvaras(.primary))
            }
        case .open(_, let url):
            buttons("Cancel") {
                Button("Sign In") { actions.openPage(url) }.buttonStyle(.aitvaras(.primary))
            }
        case .keys(let headers):
            buttons("Not Now") {
                Button("Connect", action: save)
                    .buttonStyle(.aitvaras(.primary))
                    .disabled(!complete(headers))
            }
        case .failed:
            buttons("Not Now") { Button("Try Again", action: actions.retry).buttonStyle(.aitvaras(.primary)) }
        }
    }

    private func buttons(_ cancel: String, @ViewBuilder _ primary: () -> some View) -> some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Spacer(minLength: 0)
            if let stop = actions.cancel {
                Button(cancel, action: stop).buttonStyle(.aitvaras(.secondary))
            }
            primary()
        }
    }

    private func complete(_ headers: [String]) -> Bool {
        headers.allSatisfy { !keys[$0, default: ""].trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    private func save() {
        guard case .keys(let headers) = step, complete(headers), !busy else { return }
        actions.enterKeys(keys)
        keys = [:]
    }

    private func note(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.system(size: AitvarasTokens.Text.body))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func problem(_ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(AitvarasTokens.Color.State.failed)
                .accessibilityHidden(true)
            Text(verbatim: text).fixedSize(horizontal: false, vertical: true)
        }
        .font(.system(size: AitvarasTokens.Text.body))
    }
}

/// In a chat whose project uses a server that no longer accepts its sign-in.
struct SignInAgainCard: View {
    let server: McpServerRow
    let settings: SettingsModel
    var count: @MainActor () -> String? = { nil }
    @State private var error: String?

    private var step: ConnectStep { ConnectStep(settings.signIns[server.id]) }

    var body: some View {
        ConnectCard(
            name: server.name, address: server.target, place: "For chats on this Mac", step: step, error: error,
            count: count(), actions: actions)
    }

    private var actions: ConnectActions {
        var actions = ConnectActions()
        actions.signIn = signIn
        actions.retry = signIn
        actions.openPage = settings.openSignIn
        actions.cancel = { settings.putOffSignIn(server.id) }
        return actions
    }

    private func signIn() {
        error = nil
        Task {
            do { try await settings.signIn(server.id) } catch { self.error = AppSession.describe(error) }
        }
    }
}
