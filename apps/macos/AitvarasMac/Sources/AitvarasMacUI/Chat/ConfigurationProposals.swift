import AitvarasCore
import AitvarasTokens
import SwiftUI

struct ConfigurationProposals: View {
    let proposals: [ProposalView]
    let target: ChatTarget
    @State private var contentHeight: CGFloat = 120

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                ForEach(proposals, id: \.id) { proposal in
                    ConfigurationProposalCard(proposal: proposal, target: target)
                        .id(proposal.revision)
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

private struct ConfigurationProposalCard: View {
    let proposal: ProposalView
    let target: ChatTarget
    @State private var expanded: Bool
    @State private var credentials: [ProposalFieldView: String] = [:]
    @State private var submitting = false
    @State private var error: String?

    init(proposal: ProposalView, target: ChatTarget) {
        self.proposal = proposal
        self.target = target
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
                    ConfigurationServerReview(proposal: proposal.id, server: server, target: target)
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
                switch target {
                case .mac(let core):
                    try await core.decideProposal(id: proposal.id, revision: proposal.revision,
                                                  approve: approve, credentials: fields)
                case .device(let core):
                    try await core.decideProposal(id: proposal.id, revision: proposal.revision,
                                                  approve: approve, credentials: fields)
                }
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
    @State private var choices: [String: ToolMarkKind] = [:]
    @State private var error: String?
    @State private var working = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text(server.name).fontWeight(.semibold)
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
        .onChange(of: server.status) {
            choices.removeAll()
            error = nil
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
        working = true
        error = nil
        Task {
            defer { working = false }
            do {
                switch target {
                case .mac(let core):
                    try await core.reviewProposalServer(proposal: proposal, server: server.id, picks: picks)
                case .device(let core):
                    try await core.reviewProposalServer(proposal: proposal, server: server.id, picks: picks)
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}
