import AitvarasCore
import AitvarasTokens
import SwiftUI

struct ConfigurationProposals: View {
    let proposals: [ProposalView]
    let target: ChatTarget
    let settings: SettingsModel
    /// The device the chat runs on, by name.
    let device: String
    @State private var contentHeight: CGFloat = 120

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                ForEach(proposals, id: \.id) { proposal in
                    if let connect = proposal.connects {
                        ConnectProposal(
                            proposal: proposal, connect: connect, target: target, settings: settings, device: device)
                            .id(proposal.revision)
                    } else {
                        ConfigurationProposalCard(
                            proposal: proposal, target: target, settings: settings, device: device)
                            .id(proposal.revision)
                    }
                }
            }
            .padding(AitvarasTokens.Space.md)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { contentHeight = $0 }
        }
        .defaultScrollAnchor(.top)
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: min(contentHeight, 290))
    }
}

extension ProposalView {
    /// The hosted server this proposal is about, when it is about nothing
    /// else and wasn't turned down: it gets the connect card.
    var connects: ProposalConnectView? {
        guard changes.count == 1, status != "rejected" else { return nil }
        return changes[0].connect
    }
}

extension ChatTarget {
    func decide(_ proposal: ProposalView, approve: Bool, credentials: [ProposalCredential] = []) async throws {
        switch self {
        case .mac(let core):
            try await core.decideProposal(
                id: proposal.id, revision: proposal.revision, approve: approve, credentials: credentials)
        case .device(let core):
            try await core.decideProposal(
                id: proposal.id, revision: proposal.revision, approve: approve, credentials: credentials)
        }
    }

    func review(proposal: String, server: String, picks: [ProposalToolChoice]?) async throws {
        switch self {
        case .mac(let core): try await core.reviewProposalServer(proposal: proposal, server: server, picks: picks)
        case .device(let core): try await core.reviewProposalServer(proposal: proposal, server: server, picks: picks)
        }
    }

    func enterKeys(proposal: String, server: ProposalServerView, keys: [String: String]) async throws {
        let keys = keys.map { ProposalCredential(server: server.name, field: $0.key, value: $0.value) }
        switch self {
        case .mac(let core): try await core.enterServerKey(proposal: proposal, server: server.id, keys: keys)
        case .device(let core): try await core.enterServerKey(proposal: proposal, server: server.id, keys: keys)
        }
    }
}

/// "Connect <service>": one card from the question to the connected server.
private struct ConnectProposal: View {
    let proposal: ProposalView
    let connect: ProposalConnectView
    let target: ChatTarget
    let settings: SettingsModel
    let device: String
    @State private var busy = false
    @State private var error: String?
    /// A server that was connected before the chat was opened takes one line.
    @State private var expanded: Bool

    init(
        proposal: ProposalView, connect: ProposalConnectView, target: ChatTarget, settings: SettingsModel,
        device: String
    ) {
        self.proposal = proposal
        self.connect = connect
        self.target = target
        self.settings = settings
        self.device = device
        _expanded = State(initialValue: proposal.servers.first?.status != "enabled")
    }

    private var server: ProposalServerView? { proposal.servers.first }

    private var step: ConnectStep {
        guard proposal.status == "approved" else { return .ask }
        guard let server else { return .connecting }
        return ConnectStep(server, signIn: settings.signIns[server.id], here: target.isMac)
    }

    var body: some View {
        if expanded {
            card
        } else {
            Button { expanded = true } label: {
                Label(step.title(connect.name), systemImage: "checkmark.circle")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .help("Show its tools")
        }
    }

    private var card: some View {
        ConnectCard(
            name: connect.name, address: connect.address, place: "\(connect.scope), on \(connect.location)",
            warning: proposal.changes.first?.warning, headers: connect.headers, step: step, device: device, error: error, busy: busy,
            actions: actions)
            .onChange(of: step) { error = nil }
    }

    private var actions: ConnectActions {
        var actions = ConnectActions()
        actions.connect = { run { try await target.decide(proposal, approve: true) } }
        if proposal.status == "pending" {
            actions.cancel = { run { try await target.decide(proposal, approve: false) } }
        }
        if let server {
            actions.follow(server, of: proposal.id, target: target, settings: settings, step: step, run: run)
        }
        return actions
    }

    private func run(_ work: @escaping () async throws -> Void) {
        busy = true
        error = nil
        Task {
            defer { busy = false }
            do { try await work() } catch { self.error = AppSession.describe(error) }
        }
    }
}

extension ConnectActions {
    /// What the steps after the approval do.
    @MainActor
    mutating func follow(
        _ server: ProposalServerView, of proposal: String, target: ChatTarget, settings: SettingsModel,
        step: ConnectStep, run: @escaping (@escaping () async throws -> Void) -> Void
    ) {
        signIn = { run { try await settings.signIn(server.id) } }
        openPage = settings.openSignIn
        enterKeys = { keys in run { try await target.enterKeys(proposal: proposal, server: server, keys: keys) } }
        retry = {
            run {
                if server.needsSignIn {
                    try await settings.signIn(server.id)
                } else {
                    try await target.review(proposal: proposal, server: server.id, picks: nil)
                }
            }
        }
        if case .open = step { cancel = { settings.cancelSignIn(server.id) } }
    }
}

private struct ConfigurationProposalCard: View {
    let proposal: ProposalView
    let target: ChatTarget
    let settings: SettingsModel
    let device: String
    @State private var expanded: Bool
    @State private var credentials: [ProposalFieldView: String] = [:]
    @State private var submitting = false
    @State private var error: String?

    init(proposal: ProposalView, target: ChatTarget, settings: SettingsModel, device: String) {
        self.proposal = proposal
        self.target = target
        self.settings = settings
        self.device = device
        _expanded = State(initialValue: proposal.status == "pending")
    }

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                if proposal.revision > 1, proposal.status == "pending" {
                    Text("The previous values changed. Review this updated proposal.")
                }
                ForEach(Array(proposal.changes.enumerated()), id: \.offset) { _, change in
                    VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                        Text(change.label).fontWeight(.semibold)
                        Text("Before \(change.before)").foregroundStyle(.secondary)
                        Text("After \(change.after)").textSelection(.enabled)
                        if let warning = change.warning {
                            Label(warning, systemImage: "exclamationmark.triangle")
                        }
                    }
                }
                ForEach(proposal.servers, id: \.id) { server in
                    ConfigurationServerReview(
                        proposal: proposal.id, server: server, target: target, settings: settings, device: device)
                }
                if proposal.status == "pending" {
                    ForEach(proposal.fields, id: \.self) { field in
                        SecureField("\(field.server): \(field.field)", text: Binding(
                            get: { credentials[field, default: ""] },
                            set: { credentials[field] = $0 }
                        ))
                    }
                    if let error {
                        Text(error).foregroundStyle(.red)
                    }
                    HStack {
                        Button("Reject") { decide(approve: false) }
                            .buttonStyle(.aitvaras(.secondary))
                        Button("Approve") { decide(approve: true) }
                            .buttonStyle(.aitvaras(.primary))
                            .disabled(proposal.fields.contains { credentials[$0, default: ""].isEmpty })
                    }
                    .disabled(submitting)
                }
                if proposal.status == "rejected" {
                    if proposal.mayRepeat {
                        Text("The agent can draft this proposal again.")
                    } else {
                        Button("Allow Proposal Again", action: allowAgain)
                            .buttonStyle(.aitvaras(.secondary))
                            .disabled(submitting)
                    }
                    if let error { Text(error).foregroundStyle(AitvarasTokens.Color.Accent.destructive) }
                }
            }
            .padding(.top, AitvarasTokens.Space.sm)
        } label: {
            Text(title).fontWeight(.semibold)
        }
        .padding(AitvarasTokens.Space.md)
        .glassPanel(radius: AitvarasTokens.Radius.lg)
        .onChange(of: proposal.status) {
            credentials.removeAll()
            expanded = proposal.status == "pending" || !proposal.servers.isEmpty
        }
    }

    private var title: String {
        switch proposal.status {
        case "approved": "Configuration proposal approved"
        case "rejected": "Configuration proposal rejected"
        default: "Review configuration changes"
        }
    }

    private func allowAgain() {
        submitting = true
        error = nil
        Task {
            defer { submitting = false }
            do {
                switch target {
                case .mac(let core):
                    try await core.allowProposalAgain(id: proposal.id, revision: proposal.revision)
                case .device(let core):
                    try await core.allowProposalAgain(id: proposal.id, revision: proposal.revision)
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }

    private func decide(approve: Bool) {
        submitting = true
        error = nil
        let fields = approve ? credentials.map {
            ProposalCredential(server: $0.key.server, field: $0.key.field, value: $0.value)
        } : []
        Task {
            defer { submitting = false }
            do {
                try await target.decide(proposal, approve: approve, credentials: fields)
                credentials.removeAll()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

private struct ConfigurationServerReview: View {
    let proposal: String
    let server: ProposalServerView
    let target: ChatTarget
    let settings: SettingsModel
    let device: String
    @State private var choices: [String: ToolMarkKind] = [:]
    @State private var error: String?
    @State private var working = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text(server.name).fontWeight(.semibold)
            if server.hosted {
                ConnectSteps(name: server.name, step: step, device: device, error: error, busy: working, actions: actions)
            } else {
                command
            }
        }
        .onChange(of: server.status) {
            choices.removeAll()
            error = nil
        }
    }

    private var step: ConnectStep {
        ConnectStep(server, signIn: settings.signIns[server.id], here: target.isMac)
    }

    private var actions: ConnectActions {
        var actions = ConnectActions()
        actions.follow(server, of: proposal, target: target, settings: settings, step: step, run: run)
        return actions
    }

    /// A command: the user looks at its tools before it is turned on.
    @ViewBuilder private var command: some View {
            switch server.status {
            case "enabled":
                Label("Server is on", systemImage: "checkmark.circle")
            case "ready":
                if server.tools.isEmpty {
                    Text("The server connected and reported no tools.")
                }
                ForEach(server.tools, id: \.tool) { tool in
                    Picker(tool.tool, selection: Binding(
                        get: { choices[tool.tool, default: tool.mark] },
                        set: { choices[tool.tool] = $0 }
                    )) {
                        if tool.mark == .read { Text("Read").tag(ToolMarkKind.read) }
                        if tool.mark != .critical { Text("Change").tag(ToolMarkKind.change) }
                        Text("Critical").tag(ToolMarkKind.critical)
                    }
                }
                Button("Turn On Server") {
                    submit(choices.map { name, mark in
                        ProposalToolChoice(name: name, risk: riskName(mark))
                    })
                }
                .buttonStyle(.aitvaras(.primary))
                .disabled(working)
            default:
                Text(server.status == "failed" ? "Connection check failed." : "Waiting for a connection check.")
                Button("Check Connection") { submit(nil) }
                    .buttonStyle(.aitvaras(.secondary))
                    .disabled(working)
            }
            if let error {
                Text(error).foregroundStyle(.red)
            }
    }

    private func riskName(_ mark: ToolMarkKind) -> String {
        switch mark {
        case .read: "read"
        case .change: "reversibleWrite"
        case .critical: "confirmable"
        }
    }

    private func submit(_ picks: [ProposalToolChoice]?) {
        run { try await target.review(proposal: proposal, server: server.id, picks: picks) }
    }

    private func run(_ work: @escaping () async throws -> Void) {
        working = true
        error = nil
        Task {
            defer { working = false }
            do {
                try await work()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}
