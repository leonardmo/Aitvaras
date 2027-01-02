import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The Agents group of a device's page (#344; agents.md, "Account
/// profiles"): each account with its version and its sign-in, all in its
/// own row, then Add Agent…. The same for this Mac and every other device.
struct AgentsGroup: View {
    let session: AppSession
    let place: Place
    @State private var renaming: AgentAccount?
    @State private var removing: AgentAccount?
    @State private var showsLicenses = false

    private var device: PairedDevice? { place.deviceId.flatMap(session.device) }
    private var accounts: [AgentAccount] { session.accounts(on: place) ?? [] }
    private var needsAgent: Bool { session.needsAgent(on: place) }
    private var logins: [LoginRow] { session.logins(on: place) }
    /// The code servers' CLIs that are there: GitHub's and GitLab's.
    private var forges: [CliRow] {
        session.clis(on: place).filter { $0.cli.agent == nil && $0.state != .missing }
    }

    var body: some View {
        Group {
            SettingsGroup(title: "Agents") {
                ForEach(accounts, id: \.id) { account in
                    if let cli = account.agent.signIn {
                        row(account.title, hint(account), cli, account.id, account.state, account.problem, account.modelsProblem) {
                            Menu {
                                Button("Rename…") { renaming = account }
                                Button("Remove…", role: .destructive) { removing = account }
                            } label: {
                                Image(systemName: "ellipsis")
                            }
                            .menuStyle(.borderlessButton)
                            .menuIndicator(.hidden)
                            .fixedSize()
                            .accessibilityLabel("Options for \(account.title)")
                        }
                    }
                }
                if let pi = session.pi(on: place) {
                    SettingsRow(label: "Pi", hint: piHint(pi)) {
                        // Other devices keep theirs next to their own Pi.
                        if place == .mac, pi.found {
                            Button("Licenses…") { showsLicenses = true }
                                .buttonStyle(.aitvaras(.secondary, size: .sm))
                        }
                    }
                }
                SettingsRow(
                    label: needsAgent ? "No agents yet" : "Another agent or account",
                    hint: needsAgent ? "Chats on \(session.name(of: place)) need one." : ""
                ) {
                    Button("Add Agent…") { session.addingAgent = AddAgentRequest(place: place) }
                        .buttonStyle(.aitvaras(needsAgent ? .primary : .secondary, size: .sm))
                }
            }
            if !forges.isEmpty {
                SettingsGroup(title: "Code servers") {
                    ForEach(forges, id: \.cli) { forge in
                        row(forge.title, forge.cli.forgeHint, forge.cli, nil, forge.state, forge.problem) {}
                    }
                }
            }
        }
        .sheet(isPresented: $showsLicenses) { LicensesSheet(title: "Licenses of Pi", text: piNotices()) }
        .sheet(item: $renaming) { account in
            NameSheet(title: "Rename \(account.title)", placeholder: "Name, such as Work", text: account.name) {
                session.renameAgent(account, to: $0, on: place)
            }
        }
        .confirmationDialog(
            "Remove \(removing?.title ?? "")?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            presenting: removing
        ) { account in
            Button("Remove", role: .destructive) { session.removeAgent(account, on: place) }
        } message: { _ in
            Text("It's signed out and new chats can't use it. Its chats stay readable.")
        }
    }

    private func piHint(_ pi: BundledPi) -> String {
        pi.found ? "Version \(pi.version). Comes with Aitvaras, for local models."
            : "Missing from Aitvaras on \(session.name(of: place)), so local models can't run there."
    }

    private func hint(_ account: AgentAccount) -> String {
        account.state == .apiKey ? "Signed in with an API key. Sign In switches to your subscription."
            : ""
    }

    private func row(
        _ title: String, _ hint: String, _ cli: SignInCli, _ account: String?, _ state: SignInState,
        _ unchecked: String?, _ unlisted: String? = nil, @ViewBuilder options: () -> some View
    ) -> some View {
        let spot = SignInSpot(place: place, cli: cli, account: account)
        let signIn = AccountSignIn(
            spot, state: state, unchecked: unchecked, unlisted: unlisted, logins: logins,
            problem: session.signInProblems[spot])
        let card = signIn.login.flatMap { device?.card(forLogin: $0.id) }
        return AccountRow(
            title: title, hint: hint, state: state, signIn: signIn, starting: session.signInsStarting.contains(spot),
            device: session.name(of: place), relayProblem: signIn.login.flatMap { device?.relays.problems[$0.id] },
            actions: SignInActions(
                start: { session.signIn(cli, account: account, on: place) },
                checkAgain: { session.checkSignIns(on: place) },
                cancel: { session.cancelSignIn($0, at: spot) },
                openBrowser: { login in Task { await session.openSignIn(login, on: place) } },
                openCodePage: { session.openCodePage($0) },
                paste: { await session.pasteCode($1, for: $0, at: spot) }),
            approvable: card != nil
        ) {
            options()
        } approval: {
            if let device, let card {
                ApprovalCardBox(card: PlacedCard(place: place, card: card, deviceName: device.name), session: session)
                    .id(card.id)
            } else {
                Text("Waiting for approval on \(session.name(of: place)).")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
        }
    }
}

/// The licenses of something Aitvaras ships or downloads.
struct LicensesSheet: View {
    @Environment(\.dismiss) private var dismiss
    let title: String
    /// In parts, so only the visible ones are laid out.
    private let parts: [String]

    init(title: String, text: String) {
        self.title = title
        parts = text.components(separatedBy: "\n\n")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            Text(title).font(.aitvaras(.title3, weight: .semibold))
            ScrollView {
                LazyVStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                    ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                        Text(verbatim: part)
                            .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            HStack {
                Spacer()
                Button("Done") { dismiss() }
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(
            width: AitvarasTokens.Layout.settingsWidth, height: AitvarasTokens.Layout.windowMinHeight)
    }
}

extension AgentAccount: Identifiable {}

/// Where Add Agent… adds one.
struct AddAgentRequest: Identifiable {
    let place: Place
    var id: Place { place }
}

/// Add Agent…: which one and, for a second account, its name. The sign-in
/// starts right after.
struct AddAgentSheet: View {
    let session: AppSession
    let place: Place
    @State private var agent: ChatAgent = .claudeCode
    @State private var name = ""
    @State private var adding = false
    @Environment(\.dismiss) private var dismiss

    private var cli: CliRow? { session.clis(on: place).first { $0.cli == agent.signIn } }
    private var missing: Bool { cli?.state == .missing }
    private var program: AgentProgram? { session.programs(on: place).first { $0.agent == agent } }
    private var needsName: Bool { session.accounts(on: place)?.contains { $0.agent == agent } == true }
    private var trimmed: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text("Add an agent").font(.aitvaras(.title3, weight: .semibold))
                Text(place == .mac ? "On this Mac" : "On \(session.name(of: place))")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            SegmentedControl(
                label: "Agent", options: ChatAgent.all.map { ($0, $0.title) }, selection: $agent)
            if let program, missing, program.offersInstall {
                AgentInstall(session: session, place: place, program: program)
            } else if missing {
                install
            } else if needsName {
                TextField("Name, such as Work", text: $name)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(add)
                Text("\(agent.title) is set up here already. This adds another account.")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Add", action: add)
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canAdd)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.sheetWidth)
        .task { await session.lookForVersions(on: place) }
    }

    private var canAdd: Bool { !adding && cli != nil && !missing && (!needsName || !trimmed.isEmpty) }

    @ViewBuilder private var install: some View {
        let tools = place.deviceId.flatMap(session.device)?.details?.tools ?? []
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text("\(agent.title) isn't installed on \(session.name(of: place)). Install it, then come back.")
                .fixedSize(horizontal: false, vertical: true)
            if let command = agent.installCommand(in: tools) {
                Text(command)
                    .font(.aitvaras(.footnote, mono: true))
                    .textSelection(.enabled)
            }
            Link("How to install it", destination: agent.installGuide)
        }
    }

    private func add() {
        guard canAdd else { return }
        adding = true
        Task {
            let added = await session.addAgent(agent, name: needsName ? trimmed : "", on: place)
            adding = false
            if added { dismiss() }
        }
    }
}

extension ChatAgent {
    /// How the device whose report named `tools` installs it. A tool goes by
    /// its program's name there, not by its title.
    func installCommand(in tools: [ToolRow]) -> String? {
        tools.first { $0.name == backend }?.install
    }
}

/// One name to type, for a sheet.
struct NameSheet: View {
    let title: String
    let placeholder: String
    @State var text: String
    let save: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    private var trimmed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            Text(title).font(.aitvaras(.title3, weight: .semibold))
            TextField(placeholder, text: $text)
                .textFieldStyle(.roundedBorder)
                .onSubmit(done)
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Rename", action: done)
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(trimmed.isEmpty)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.sheetWidth)
    }

    private func done() {
        guard !trimmed.isEmpty else { return }
        save(trimmed)
        dismiss()
    }
}

/// "Reachable on" and "Port" (D9): the device's addresses, each with what
/// it is, and the port it answers on.
struct NetworkGroup: View {
    let network: NetworkView
    /// The registry's rows for the two settings.
    let rows: [SettingRow]
    var highlighted: String?
    let change: (String, String?) -> Void

    @State private var port = ""
    @FocusState private var typing: Bool

    private var addresses: SettingRow? { rows.first { $0.control == .addresses } }
    private var portRow: SettingRow? { rows.first { $0.control == .port } }
    private var chosen: [String] { network.addresses.filter(\.chosen).map(\.address) }

    var body: some View {
        SettingsGroup(title: "Network") {
            if let row = addresses {
                SettingsRow(
                    label: "Reachable on all networks",
                    hint: network.fixedAddress.map { "Started with \($0), which wins over this setting." } ?? row.hint,
                    highlighted: highlighted == row.id
                ) {
                    Toggle("All networks", isOn: Binding(get: { network.allNetworks }, set: { setAll($0, row.id) }))
                        .toggleStyle(.aitvaras)
                        .labelsHidden()
                        .disabled(network.fixedAddress != nil || (network.allNetworks && network.addresses.isEmpty))
                }
                if !network.allNetworks {
                    ForEach(network.addresses, id: \.address) { address in
                        SettingsRow(label: address.address, hint: address.label.title(address.interface)) {
                            Toggle(address.address, isOn: Binding(
                                get: { address.chosen },
                                set: { change(row.id, Self.json(chosen, address.address, on: $0)) }))
                                .toggleStyle(.aitvaras)
                                .labelsHidden()
                                .disabled(network.fixedAddress != nil)
                        }
                    }
                }
            }
            if let row = portRow {
                SettingsRow(label: row.name, hint: network.problem ?? row.hint, highlighted: highlighted == row.id) {
                    TextField("Port", text: $port)
                        .textFieldStyle(.roundedBorder)
                        .multilineTextAlignment(.trailing)
                        .monospacedDigit()
                        .frame(width: AitvarasTokens.Layout.numberFieldWidth)
                        .focused($typing)
                        .onSubmit { commit(row) }
                        .onChange(of: typing) { _, now in if !now { commit(row) } }
                        .onChange(of: network.port, initial: true) { if !typing { port = String(network.port) } }
                }
            }
        }
    }

    /// Off starts with the addresses it has now, so nothing is cut off
    /// before the user takes one away.
    private func setAll(_ all: Bool, _ id: String) {
        change(id, all ? nil : SettingJSON.array(network.addresses.filter { $0.label != .missing }.map(\.address)))
    }

    /// The setting after switching `address`. With none left it is all
    /// networks again, which is what an empty list means.
    static func json(_ chosen: [String], _ address: String, on: Bool) -> String? {
        let next = chosen.filter { $0 != address } + (on ? [address] : [])
        return next.isEmpty ? nil : SettingJSON.array(next)
    }

    /// A port the setting takes; `nil` for anything else.
    static func port(_ text: String) -> UInt16? {
        UInt16(text.trimmingCharacters(in: .whitespaces)).flatMap { $0 >= 1024 ? $0 : nil }
    }

    private func commit(_ row: SettingRow) {
        guard let value = Self.port(port), value != network.port else {
            port = String(network.port)
            return
        }
        change(row.id, String(value))
    }
}

extension AddressLabel {
    /// "Local network (en0)".
    func title(_ interface: String) -> String {
        let title = switch self {
        case .localNetwork: "Local network"
        case .likelyVpn: "Likely a VPN"
        case .public: "Public"
        case .missing: "Not here now"
        }
        return interface.isEmpty || self == .missing ? title : "\(title) (\(interface))"
    }
}
