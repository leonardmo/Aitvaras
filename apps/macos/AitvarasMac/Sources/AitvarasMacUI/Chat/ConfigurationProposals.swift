import AitvarasCore
import AitvarasTokens
import SwiftUI

extension ProposalView {
    /// The hosted server this proposal is about, when it is about nothing
    /// else and wasn't turned down: it gets the connect card.
    var connects: ProposalConnectView? {
        guard changes.count == 1, status != "rejected" else { return nil }
        return changes[0].connect
    }

    /// What the card asks. A skill alone is asked for by its name.
    var question: String {
        guard changes.count == 1, let skill = changes[0].skill else { return "Change your configuration?" }
        return skill.replaces ? "Change the skill “\(skill.name)”?" : "Add the skill “\(skill.name)”?"
    }

    /// Servers that just connected only tell so.
    var waits: Bool {
        status == "pending" || status == "approved" && (servers.isEmpty || servers.contains { $0.status != "enabled" })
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

    func decline(proposal: String, server: String) async throws {
        switch self {
        case .mac(let core): try await core.declineProposalServer(proposal: proposal, server: server)
        case .device(let core): try await core.declineProposalServer(proposal: proposal, server: server)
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
struct ConnectProposal: View {
    let proposal: ProposalView
    let connect: ProposalConnectView
    let target: ChatTarget
    let settings: SettingsModel
    let device: String
    let count: @MainActor () -> String?
    @Environment(\.cardTakesAnswer) private var takesAnswer
    @State private var busy = false
    @State private var error: String?
    /// A server that was connected before the chat was opened takes one line.
    @State private var expanded: Bool

    init(
        proposal: ProposalView, connect: ProposalConnectView, target: ChatTarget, settings: SettingsModel,
        device: String, count: @escaping @MainActor () -> String? = { nil }
    ) {
        self.proposal = proposal
        self.connect = connect
        self.count = count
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
            count: count(), actions: actions)
            .onChange(of: step) { error = nil }
    }

    private var actions: ConnectActions {
        var actions = ConnectActions()
        actions.connect = { run { try await target.decide(proposal, approve: true) } }
        if proposal.status == "pending" {
            actions.cancel = { run { try await target.decide(proposal, approve: false) } }
        }
        if let server {
            actions.follow(server, of: proposal.id, target: target, settings: settings, decline: "Not Now", run: run)
        }
        return actions
    }

    private func run(_ work: @escaping () async throws -> Void) {
        guard takesAnswer() else { return }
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
        decline title: String, run: @escaping (@escaping () async throws -> Void) -> Void
    ) {
        // Through the card's own check: it notices when the server has no
        // browser sign-in after all, and asks for a key.
        let check = { run { try await target.review(proposal: proposal, server: server.id, picks: nil) } }
        signIn = check
        retry = check
        openPage = settings.openSignIn
        enterKeys = { keys in run { try await target.enterKeys(proposal: proposal, server: server, keys: keys) } }
        decline = Decline(title: title) { run { try await target.decline(proposal: proposal, server: server.id) } }
    }
}

/// A configuration proposal that needs the user (settings-and-proposals.md):
/// what changes, then the answer, then the check of a new server. It goes
/// once it's decided; the details keep it with the answer.
struct ConfigurationProposalCard: View {
    let proposal: ProposalView
    /// Neither is there in the gallery.
    let target: ChatTarget?
    /// Holds the marks of a server's tools where they outlive this view.
    /// Without a default, so nobody forgets to pass it on.
    let kept: CardInputs?
    var settings: SettingsModel?
    var device = "the other device"
    var count: @MainActor () -> String? = { nil }
    @Environment(\.cardSource) private var source
    @Environment(\.cardTakesAnswer) private var takesAnswer
    @State private var credentials: [ProposalFieldView: String] = [:]
    @State private var submitting = false
    @State private var error: String?

    private var pending: Bool { proposal.status == "pending" }
    private var tone: CardContent.Tone { proposal.waits ? .needsYou : .quiet }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            CardHead(
                symbol: "slider.horizontal.3",
                title: pending ? proposal.question : proposal.waits ? "Finish setting up" : "All set up",
                subtitle: pending && proposal.revision > 1 ? "The previous values changed. Review this update." : nil,
                tone: tone, count: count())
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                if pending {
                    ForEach(Array(proposal.changes.enumerated()), id: \.offset) { _, change in row(change) }
                }
                ForEach(proposal.servers, id: \.id) { server in
                    ConfigurationServerReview(
                        proposal: proposal.id, server: server, target: target, kept: kept, settings: settings,
                        device: device)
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
                CardLine()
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
        .background { CardSurface(tone: tone) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(proposal.waits
            ? CardSource.label(waits: true, from: source, "configuration changes") : "Configuration changes")
        .onChange(of: proposal.status) { credentials.removeAll() }
    }

    private func row(_ change: ProposalChangeView) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            if let skill = change.skill {
                SkillText(skill: skill, named: proposal.changes.count > 1)
            } else {
                Text(verbatim: change.label).fontWeight(AitvarasTokens.FontWeight.semibold)
                Text(verbatim: "Before: \(change.before)").foregroundStyle(AitvarasTokens.Color.Text.secondary)
                Text(verbatim: "After: \(change.after)").textSelection(.enabled)
            }
            if let warning = change.warning {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(AitvarasTokens.Color.Risk.text)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func decide(approve: Bool) {
        guard takesAnswer() else { return }
        submitting = true
        error = nil
        let fields = approve ? credentials.map {
            ProposalCredential(server: $0.key.server, field: $0.key.field, value: $0.value)
        } : []
        Task {
            defer { submitting = false }
            do {
                try await target?.decide(proposal, approve: approve, credentials: fields)
                credentials.removeAll()
            } catch {
                self.error = AppSession.describe(error)
            }
        }
    }
}

struct ConfigurationServerReview: View {
    let proposal: String
    let server: ProposalServerView
    /// Neither is there in the gallery.
    let target: ChatTarget?
    let kept: CardInputs?
    let settings: SettingsModel?
    let device: String
    @Environment(\.cardTakesAnswer) private var takesAnswer
    @State private var own = CardInputs()
    @State private var showsAll = false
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
            choices = [:]
            error = nil
        }
    }

    /// Marks for these tools as they are now: others never take them over.
    private var choices: [String: ToolMarkKind] {
        get { (kept ?? own).marks[Self.key(server)] ?? [:] }
        nonmutating set { (kept ?? own).marks[Self.key(server)] = newValue }
    }

    static func key(_ server: ProposalServerView) -> String {
        "\(server.id) \(server.tools.map { "\($0.tool) \($0.mark)" })"
    }

    private var step: ConnectStep {
        ConnectStep(server, signIn: settings?.signIns[server.id], here: target?.isMac ?? true)
    }

    private var actions: ConnectActions {
        var actions = ConnectActions()
        guard let target, let settings else {
            actions.decline = .init(title: "Reject") {}
            return actions
        }
        actions.follow(server, of: proposal, target: target, settings: settings, decline: "Reject", run: run)
        return actions
    }

    /// A command: the user looks at its tools before it is turned on.
    @ViewBuilder private var command: some View {
            if let message = ConnectSteps.message(step, error: error, busy: working) { ConnectProblemLine(text: message) }
            switch server.status {
            case "enabled":
                Label("Server is on", systemImage: "checkmark.circle")
            case "ready":
                tools
                foot {
                    Button("Turn On Server") {
                        submit(choices.map { name, mark in
                            ProposalToolChoice(name: name, risk: riskName(mark))
                        })
                    }
                    .buttonStyle(.aitvaras(.primary))
                }
            default:
                if server.status != "failed" { Text("Waiting for a connection check.") }
                foot {
                    Button(server.status == "failed" ? "Try Again" : "Check Connection") { submit(nil) }
                        .buttonStyle(.aitvaras(.primary))
                }
            }
    }

    /// Reject stays usable while a check runs.
    private func foot(@ViewBuilder _ primary: () -> some View) -> some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Spacer(minLength: 0)
            Button("Reject") { run { try await target?.decline(proposal: proposal, server: server.id) } }
                .buttonStyle(.aitvaras(.secondary))
            primary().disabled(working)
        }
    }

    /// How many a card shows at once; more are folded behind their counts.
    static let mostTools = 8

    @ViewBuilder private var tools: some View {
        Text(ToolCounts.text(server.tools.map { choices[$0.tool, default: $0.mark] }))
        if server.tools.count <= Self.mostTools {
            ForEach(server.tools, id: \.tool, content: picker)
        } else {
            if showsAll {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                        ForEach(server.tools, id: \.tool, content: picker)
                    }
                }
                .frame(height: 280)
            }
            Button(showsAll ? "Show less" : "Show all \(server.tools.count) tools") { showsAll.toggle() }
                .buttonStyle(.aitvaras(.plain))
        }
    }

    private func picker(_ tool: ToolMarkView) -> some View {
        Picker(tool.tool, selection: Binding(
            get: { choices[tool.tool, default: tool.mark] },
            set: { choices[tool.tool] = $0 }
        )) {
            if tool.mark == .read { Text("Read").tag(ToolMarkKind.read) }
            if tool.mark != .critical { Text("Change").tag(ToolMarkKind.change) }
            Text("Critical").tag(ToolMarkKind.critical)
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
        run { try await target?.review(proposal: proposal, server: server.id, picks: picks) }
    }

    private func run(_ work: @escaping () async throws -> Void) {
        guard takesAnswer() else { return }
        working = true
        error = nil
        Task {
            defer { working = false }
            do {
                try await work()
            } catch {
                self.error = AppSession.describe(error)
            }
        }
    }
}
