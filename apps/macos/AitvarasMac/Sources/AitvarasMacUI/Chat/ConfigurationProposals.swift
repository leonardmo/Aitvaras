import AitvarasCore
import AitvarasTokens
import SwiftUI

/// A configuration proposal that needs the user (settings-and-proposals.md):
/// what changes, then the answer, then the check of a new server. It goes
/// once it's decided; the details keep it with the answer.
struct ConfigurationProposalCard: View {
    let proposal: ProposalView
    /// None in the gallery.
    let target: ChatTarget?
    var count: @MainActor () -> String? = { nil }
    @State private var credentials: [ProposalFieldView: String] = [:]
    @State private var submitting = false
    @State private var error: String?

    private var pending: Bool { proposal.status == "pending" }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            CardHead(
                symbol: "slider.horizontal.3",
                title: pending ? "Change your configuration?" : "Finish setting up",
                subtitle: pending && proposal.revision > 1 ? "The previous values changed. Review this update." : nil,
                tone: .needsYou, count: count())
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                if pending {
                    ForEach(Array(proposal.changes.enumerated()), id: \.offset) { _, change in row(change) }
                }
                ForEach(proposal.servers, id: \.id) { server in
                    ConfigurationServerReview(proposal: proposal.id, server: server, target: target)
                }
                if pending {
                    ForEach(proposal.fields, id: \.self) { field in
                        SecureField("\(field.server): \(field.field)", text: Binding(
                            get: { credentials[field, default: ""] },
                            set: { credentials[field] = $0 }
                        ))
                        .textFieldStyle(.roundedBorder)
                    }
                }
                if let error {
                    Text(error).foregroundStyle(AitvarasTokens.Color.Accent.destructive)
                }
            }
            .font(.system(size: AitvarasTokens.Text.body))
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.bottom, 14)
            if pending {
                Rectangle().fill(AitvarasTokens.Color.Line.separator).frame(height: 1)
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Spacer(minLength: 0)
                    Button("Reject") { decide(approve: false) }
                        .buttonStyle(.aitvaras(.secondary))
                    Button("Approve") { decide(approve: true) }
                        .buttonStyle(.aitvaras(.primary))
                        .disabled(proposal.fields.contains { credentials[$0, default: ""].isEmpty })
                }
                .disabled(submitting)
                .padding(.horizontal, AitvarasTokens.Space.lg)
                .padding(.vertical, 10)
            }
        }
        .background { CardSurface(tone: .needsYou) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Needs you: configuration changes")
        .onChange(of: proposal.status) { credentials.removeAll() }
    }

    private func row(_ change: ProposalChangeView) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            Text(verbatim: change.label).fontWeight(AitvarasTokens.FontWeight.semibold)
            Text(verbatim: "Before: \(change.before)").foregroundStyle(AitvarasTokens.Color.Text.secondary)
            Text(verbatim: "After: \(change.after)").textSelection(.enabled)
            if let warning = change.warning {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(AitvarasTokens.Color.Risk.text)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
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
                case nil: break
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
    /// None in the gallery.
    let target: ChatTarget?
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
                case nil: break
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}
