import AitvarasCore
import AitvarasTokens
import SwiftUI

/// How a hosted server stands with this Mac, and what can be done about it.
enum HostedState: Equatable {
    /// Not tried since the app started, with or without a key.
    case untried
    case busy
    case signedIn
    case connected(tools: Int)
    /// Something the user has to do: the same steps as on a chat's card.
    case step(ConnectStep)

    init(signIn: McpSignIn?, connection: McpConnection?, connecting: Bool, problem: String?) {
        if connecting {
            self = .busy
        } else if case .needsKey(let reason) = connection {
            // Also when a key couldn't be saved: the field stays.
            self = .step(.keys(["Authorization"], problem: problem ?? reason))
        } else if case .failed(let reason, let hasKey) = connection {
            self = .step(.failed(problem ?? reason, keys: hasKey ? ["Authorization"] : [], saved: hasKey))
        } else if let problem {
            self = .step(.failed(problem))
        } else if let signIn, signIn.status != .signedIn {
            self = .step(ConnectStep(signIn))
        } else if case .connected(let tools) = connection {
            self = .connected(tools: tools.count)
        } else {
            self = signIn == nil ? .untried : .signedIn
        }
    }
}

/// The connection of a hosted server on this Mac: each device signs in for
/// itself.
struct HostedServerRow: View {
    let server: McpServerRow
    let model: SettingsModel

    private var signIn: McpSignIn? { model.signIns[server.id] }

    private var state: HostedState {
        HostedState(
            signIn: signIn, connection: model.connections[server.id],
            connecting: model.connecting.contains(server.id), problem: model.serverProblems[server.id])
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsRow(label: "On this Mac", hint: hint) {
                switch state {
                case .busy:
                    ProgressView().controlSize(.small)
                case .untried:
                    Button("Connect") { model.connect(server.id) }
                        .buttonStyle(.aitvaras(.secondary, size: .sm))
                case .signedIn, .connected:
                    if signIn?.status == .signedIn {
                        Button("Sign Out") { model.signOut(server.id) }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    } else {
                        Button("Check Again") { model.connect(server.id) }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    }
                case .step:
                    EmptyView()
                }
            }
            if case .step(let step) = state {
                ConnectSteps(name: server.name, address: server.target, step: step, actions: actions(step))
                    .padding(.horizontal, AitvarasTokens.Space.lg)
                    .padding(.bottom, AitvarasTokens.Space.md)
            }
        }
    }

    private var hint: String {
        switch state {
        case .untried: server.secretSettings.isEmpty ? "Not checked yet" : "Uses a key"
        case .busy: "Connecting…"
        case .signedIn: "Signed in"
        case .connected(let tools): "Connected, \(tools) \(tools == 1 ? "tool" : "tools")"
        case .step(.failed): "Not connected"
        case .step(.keys): "Needs a key"
        case .step(.signIn(again: true)): "Signed out"
        case .step: "Needs a sign-in"
        }
    }

    private func actions(_ step: ConnectStep) -> ConnectActions {
        var actions = ConnectActions()
        actions.signIn = { model.connect(server.id) }
        actions.retry = actions.signIn
        actions.openPage = model.openSignIn
        actions.enterKeys = { model.enterKey($0.values.first ?? "", for: server.id) }
        if case .open = step { actions.cancel = { model.cancelSignIn(server.id) } }
        return actions
    }
}

/// Add server: a name, its address and where it may be used. Aitvaras finds
/// out by itself whether it wants a browser sign-in, a key or nothing.
struct AddServerSheet: View {
    let model: SettingsModel
    let projects: [ProjectRow]
    /// Its page shows what the connection still wants.
    let added: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var address = ""
    @State private var project: String?
    @State private var adding = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text("Add a server").font(.aitvaras(.title3, weight: .semibold))
                Text("A hosted one, by its web address. To run one as a command, ask an agent.")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            TextField("Name", text: $name)
            TextField("https://mcp.example.com/mcp", text: $address)
                .accessibilityLabel("Address")
                .onSubmit(add)
            Picker("Use in", selection: $project) {
                Text("All projects").tag(String?.none)
                ForEach(projects, id: \.id) { Text(verbatim: $0.name).tag(String?.some($0.id)) }
            }
            if let error {
                Text(verbatim: error)
                    .foregroundStyle(AitvarasTokens.Color.Accent.destructive)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Connect", action: add)
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canAdd)
            }
        }
        .textFieldStyle(.roundedBorder)
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.sheetWidth)
    }

    private var canAdd: Bool { !adding && !trimmed(name).isEmpty && !trimmed(address).isEmpty }

    private func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func add() {
        guard canAdd else { return }
        adding = true
        error = nil
        Task {
            defer { adding = false }
            do {
                added(try await model.addServer(name: trimmed(name), address: trimmed(address), project: project))
                dismiss()
            } catch {
                self.error = AppSession.describe(error)
            }
        }
    }
}
