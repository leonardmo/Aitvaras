import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the Model chip shows and offers (#282): the agent, a model from the
/// list its CLI reported on the device that runs the chat, and an effort the model accepts. The
/// core checks every choice again; this only decides what the menu shows.
struct ModelChoice: Equatable {
    var agent: ChatAgent
    /// Empty: the CLI's own default (its CLI listed no models).
    var model: String
    var effort: String
    /// The account when it isn't the agent's first one (#344).
    var account: String?

    /// The account's id, as the core stores it.
    var backend: String { account ?? agent.backend }

    /// A new chat's choice: the remembered one where the list still has
    /// it, else the CLI's default model with its default effort.
    static func pinned(
        agent: ChatAgent, model: String, effort: String, account: String? = nil, in models: [ChatModel]
    ) -> ModelChoice {
        guard !models.isEmpty else { return ModelChoice(agent: agent, model: "", effort: "", account: account) }
        let info = models.holding(model) ?? models.first { $0.isDefault } ?? models[0]
        return ModelChoice(agent: agent, model: info.id, effort: Self.effort(effort, for: info), account: account)
    }

    /// What a new chat starts with. `here`: it runs on this Mac, whose
    /// project default is known and pinned. Another device applies its own
    /// when the user picks no model (its project's, or the last one picked
    /// there), so the chip names none then (#282).
    static func forNewChat(
        agent: ChatAgent, account: String? = nil, picked: ModelChoice?, projectDefault: ModelChoice?, here: Bool,
        in models: [ChatModel]
    ) -> ModelChoice {
        let backend = account ?? agent.backend
        let picked = picked?.backend == backend ? picked : nil
        guard here || picked?.model.isEmpty == false else {
            return ModelChoice(agent: agent, model: "", effort: "", account: account)
        }
        let chosen = picked ?? (projectDefault?.backend == backend ? projectDefault : nil)
        return .pinned(
            agent: agent, model: chosen?.model ?? "", effort: chosen?.effort ?? "", account: account, in: models)
    }

    /// The effort to keep on `model`: the chosen one where it accepts it,
    /// else its default (effort follows the model).
    static func effort(_ chosen: String, for model: ChatModel) -> String {
        if model.efforts.isEmpty { return "" }
        if model.efforts.contains(chosen) { return chosen }
        return model.defaultEffort ?? ""
    }

    /// What a new chat is started with: with no list to choose from, `nil`
    /// leaves the model to the core, which knows the project's setting.
    var sentModel: String? { model.isEmpty ? nil : model }
    var sentEffort: String? { model.isEmpty ? nil : effort }

    /// This choice with another model, keeping the effort where it can.
    func with(model info: ChatModel) -> ModelChoice {
        ModelChoice(agent: agent, model: info.id, effort: Self.effort(effort, for: info), account: account)
    }

    /// The model is no longer in its CLI's list.
    func isRetired(in models: [ChatModel]) -> Bool {
        !model.isEmpty && !models.isEmpty && models.holding(model) == nil
    }

    /// Send waits for another model. Not while the chat's device is out of
    /// reach: no other can be picked then, and the message waits and runs
    /// on the CLI's default there.
    func holdsSend(in models: [ChatModel], reachable: Bool) -> Bool {
        reachable && isRetired(in: models)
    }

    /// No model named: the CLI's own default.
    static let cliDefault = "Default model"
    /// No model named for a new chat on another device, which picks it.
    static let deviceChoice = "Device's choice"

    /// The model's name; `unnamed` stands for no model.
    func name(in models: [ChatModel], unnamed: String = Self.cliDefault) -> String {
        models.holding(model)?.name ?? (model.isEmpty ? unnamed : model)
    }

    /// The effort that applies: the chosen one, else the model's default
    /// (M2). Empty for a model without effort levels.
    func shownEffort(in models: [ChatModel]) -> String {
        guard let info = models.holding(model), !info.efforts.isEmpty else { return effort }
        return effort.isEmpty ? info.defaultEffort ?? "" : effort
    }

    /// What the chip shows (composer.md, "The Model chip says who answers"):
    /// without a named model the one the CLI calls its default, else the
    /// agent. `leavesToDevice`: another device picks, so no default is known.
    func shown(in models: [ChatModel], leavesToDevice: Bool = false) -> (name: String, effort: String) {
        guard model.isEmpty else { return (name(in: models), shownEffort(in: models)) }
        let preset = leavesToDevice ? nil : models.first(where: \.isDefault)
        let name = preset?.name ?? (agent == .pi ? "Local models" : agent.title)
        return (name, effort.isEmpty ? preset?.defaultEffort ?? "" : effort)
    }

    /// Agent, model and effort, for tooltips and VoiceOver. `account`: the
    /// agent with its account, where that is known.
    func title(in models: [ChatModel], unnamed: String = Self.cliDefault, account: String? = nil) -> String {
        let effort = shownEffort(in: models)
        return [account ?? agent.shortTitle, name(in: models, unnamed: unnamed), effort.isEmpty ? nil : effort.capitalized]
            .compactMap { $0 }
            .joined(separator: ", ")
    }
}

/// What switching a running chat to each other account does (#282), by the
/// account's id. The core words it.
enum AgentSwitch {
    /// `current`: the account the next message goes to.
    static func notes(
        _ options: [AgentOption], current: String, sessions: [BackendSessionView], handover: HandoverView?
    ) -> [String: SwitchNote] {
        let notes = switchNotes(
            rows: options.map(\.id), current: current, sessions: sessions, handover: handover)
        return Dictionary(notes.map { ($0.account, $0) }) { first, _ in first }
    }
}

extension ChatAgent {
    /// The agent mark's word on the chip.
    var shortTitle: String {
        switch self {
        case .claudeCode: "Claude"
        case .codex: "Codex"
        case .pi: "Local"
        }
    }

    /// Why it can't run on the chat's device, as the device reported; nil
    /// when it's ready or the device didn't say.
    static func problem(_ state: SignInState) -> String? {
        switch state {
        case .missing: "Not installed"
        case .signedOut: "Signed out"
        case .signedIn, .apiKey, .unknown: nil
        }
    }

    /// Its mark says where it runs, not whose it is (agent-identity.md).
    var symbol: String { "cloud" }

    /// The ones with a CLI and accounts. Local models come beside them
    /// (`LocalModels`).
    static let all: [ChatAgent] = [.claudeCode, .codex]
}

/// An agent in the picker's first column: each account has its own row once
/// the device has several of one agent.
struct AgentOption: Identifiable, Equatable {
    let agent: ChatAgent
    /// `nil` for the agent's first account.
    var account: String?
    let title: String
    let models: [ChatModel]

    var id: String { account ?? agent.backend }

    static let local = AgentOption(agent: .pi, title: "Local models", models: [])

    /// What a new chat starts on where the account may not exist: the same
    /// agent under another account, before another agent.
    static func start(_ agent: ChatAgent, account: String?, in options: [AgentOption]) -> AgentOption? {
        options.first { $0.id == account ?? agent.backend } ?? options.first { $0.agent == agent } ?? options.first
    }

    /// The accounts of `agents` where they are known, else one row each. An
    /// account offers only what its own CLI listed: another one's models may
    /// not exist on it, and the core checks a choice against its list.
    static func all(
        _ agents: [ChatAgent], accounts: [AgentAccount], models: [ChatAgent: [ChatModel]]
    ) -> [AgentOption] {
        agents.flatMap { agent -> [AgentOption] in
            let own = accounts.filter { $0.agent == agent }
            guard !own.isEmpty else {
                return [AgentOption(agent: agent, title: agent.title, models: models[agent] ?? [])]
            }
            return own.map { account in
                AgentOption(
                    agent: agent, account: account.id == agent.backend ? nil : account.id, title: account.title,
                    models: account.models)
            }
        }
    }
}

/// The Model chip and its picker (M1): three columns, agent (with its usage), then its
/// models, then the chosen model's effort levels. `agents` lists the agents
/// it may switch to: in a running chat, another one catches up on what it
/// missed (#282).
struct ModelChip: View {
    let choice: ModelChoice
    let models: [ChatAgent: [ChatModel]]
    let agents: [ChatAgent]
    /// The accounts set up on the device that runs the chat.
    var accounts: [AgentAccount] = []
    /// Each account can be picked; else only the agent (a project's default).
    var picksAccount = true
    /// The account's name on the chip where it is always said, also the main
    /// one's (a subchat's start card).
    var accountName: String?
    /// In a running chat: what switching to each other account does, by its
    /// id, for the word after its name and the line under it.
    var switching: [String: SwitchNote] = [:]
    /// Each account's limits on the chat's device, by the account's id.
    var usage: [String: [UsageReading]] = [:]
    /// Accounts that can't run on the chat's device, and why.
    var problems: [String: String] = [:]
    /// Per agent, why the chat's device can't offer a newer model (#637).
    var notes: [ChatAgent: [String]] = [:]
    /// Each model's context size, where a turn reported it.
    var sizes: [ChatAgent: [String: UInt64]] = [:]
    /// A change waits for the next turn.
    var pending = false
    /// The chat's device can take a change now.
    var reachable = true
    /// A new chat on another device: no model picked leaves it to that one.
    var leavesToDevice = false
    /// The chat's account was removed there.
    var gone = false
    /// The local models on the chat's device; `nil` where none can run.
    var local: LocalModels?
    /// Set in a restricted chat, which only local models may read: the way
    /// to a cloud model is a new chat without this one's text.
    var newChat: (() -> Void)?
    /// The picker opened: time to check the agents again.
    var opened: () -> Void = {}
    let choose: (ModelChoice) -> Void

    private var options: [AgentOption] {
        AgentOption.all(agents, accounts: picksAccount ? accounts : [], models: models)
    }
    private var current: [ChatModel] {
        options.first { $0.id == choice.backend }?.models ?? (picksAccount && !accounts.isEmpty ? [] : models[choice.agent] ?? [])
    }
    private var unnamed: String { leavesToDevice ? ModelChoice.deviceChoice : ModelChoice.cliDefault }
    /// The chosen local model, as its server stands now.
    private var localModel: LocalModel? {
        choice.agent == .pi && !choice.model.isEmpty ? (local ?? LocalModels()).model(choice.model) : nil
    }
    private var name: String { localModel?.name ?? choice.shown(in: current, leavesToDevice: leavesToDevice).name }
    private var retired: Bool { localModel.map { $0.state == .gone } ?? choice.isRetired(in: current) }
    private var symbol: String {
        if gone || retired || localModel?.state == .unreachable { return "exclamationmark.triangle" }
        if pending { return "clock" }
        guard choice.agent == .pi else { return choice.agent.symbol }
        return localModel?.cloud == true ? "cloud" : local?.symbol ?? "cpu"
    }

    var body: some View {
        let effort = choice.shown(in: current, leavesToDevice: leavesToDevice).effort
        ChipPicker(chip: Chip(
            text: gone ? "Pick an agent" : retired ? "\(name) is \(localModel == nil ? "retired" : "gone")" : name,
            symbol: symbol,
            tone: gone || retired ? .risk : .neutral, opensMenu: true,
            detail: gone || retired || effort.isEmpty ? nil : effort.capitalized,
            account: gone || retired ? nil : accountName ?? accountLabel(accounts: accounts, account: choice.account),
            detailGives: true,
            shortens: !gone)
        ) { close in
            ModelColumns(
                choice: choice, options: options, switching: switching,
                usage: usage, problems: problems, notes: notes, sizes: sizes, leavesToDevice: leavesToDevice,
                local: local, newChat: newChat, close: close
            ) { picked, done in
                choose(picked)
                if done { close() }
            }
            .onAppear(perform: opened)
            .task { await local?.watch() }
        }
        .help(help)
        .accessibilityLabel(localModel.map { "Local, \($0.name)" } ?? fullTitle)
    }

    /// Agent with account, model and effort, whatever the chip has room for.
    private var fullTitle: String {
        choice.title(
            in: current, unnamed: unnamed, account: accounts.first { $0.id == choice.backend }?.title)
    }

    private var help: String {
        let title = fullTitle
        if gone { return "This chat's account was removed. Pick another agent to go on." }
        if let localModel { return localHelp(localModel) }
        if retired {
            return "\(choice.model) is retired: "
                + (reachable ? "pick another model" : "the next message uses the default")
        }
        if pending { return "\(title), from the next message" }
        return title
    }
}

extension ModelChip {
    private func localHelp(_ model: LocalModel) -> String {
        let place = [model.name, model.server].compactMap { $0 }.joined(separator: ", ")
        let state: String? = switch model.state {
        case .checking, .ready: nil
        case .notRunning: "not running, the next message loads it"
        case .unreachable: "its server can't be reached"
        case .gone: "it can't run here any more: pick another model"
        }
        return [
            place, model.cloud ? "counts as cloud" : nil, state,
            pending && model.state != .gone ? "from the next message" : nil,
        ].compactMap { $0 }.joined(separator: ", ")
    }
}

/// The picker's three columns, divided by lines: the agents, the models of
/// the one picked there, and the chosen model's effort levels. Its size is
/// fixed, so it never jumps while choosing; a longer list scrolls.
struct ModelColumns: View {
    let choice: ModelChoice
    let options: [AgentOption]
    var switching: [String: SwitchNote] = [:]
    /// Each account's limits, where it reported any.
    var usage: [String: [UsageReading]] = [:]
    var problems: [String: String] = [:]
    /// Per agent, why the chat's device can't offer a newer model (#637).
    var notes: [ChatAgent: [String]] = [:]
    var sizes: [ChatAgent: [String: UInt64]] = [:]
    var leavesToDevice = false
    var local: LocalModels?
    /// Set in a restricted chat ([`ModelChip`]).
    var newChat: (() -> Void)?
    var close: () -> Void = {}
    /// The new choice, and whether the picker is done.
    let choose: (ModelChoice, Bool) -> Void

    /// The agent whose models are shown, before one is picked.
    @State private var browsing: String?

    /// The agents with their accounts, then the local models.
    private var rows: [AgentOption] { options.filter { $0.agent != .pi } + (local == nil ? [] : [.local]) }
    private var shown: AgentOption {
        // Also when a cloud agent was open as the chat became restricted.
        if restricted { return .local }
        return rows.first { $0.id == browsing ?? choice.backend }
            ?? AgentOption(agent: choice.agent, account: choice.account, title: choice.agent.title, models: [])
    }
    private var list: [ChatModel] { shown.models }
    private var isChosen: Bool { shown.id == choice.backend }
    private var restricted: Bool { newChat != nil }
    private var localExtra: CGFloat { shown.agent == .pi ? Self.localExtra : 0 }
    /// The chosen model, when it's of the agent shown.
    private var picked: ChatModel? {
        isChosen ? list.holding(choice.model) : nil
    }

    static let agentWidth: CGFloat = 256
    static let modelWidth: CGFloat = 184
    static let effortWidth: CGFloat = 132
    /// Local models have no effort levels, but names as long as
    /// "qwen3:30b" next to "Not running".
    static let localExtra: CGFloat = 48
    /// Rows in view before a column scrolls.
    static let rows: CGFloat = 5
    static let usageWidth: CGFloat = 36
    static let usageHeight: CGFloat = 12
    static let lineWidth: CGFloat = 1

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            column("Agent", width: Self.agentWidth) {
                ForEach(rows, content: agentRow)
                if let newChat {
                    PickerRow(title: "New Chat", detail: "Starts without this chat's text") {
                        close()
                        newChat()
                    } icon: {
                        PickerMark(symbol: "square.and.pencil")
                    } extra: {
                        EmptyView()
                    }
                }
            }
            line
            // Named after the agent on its left, whose models these are.
            column(shown.agent == .pi ? shown.title : "\(shown.title) models", width: Self.modelWidth + localExtra) {
                if (leavesToDevice && !(restricted && local == nil)) || (list.isEmpty && shown.agent != .pi) {
                    PickerRow(
                        title: leavesToDevice ? ModelChoice.deviceChoice : ModelChoice.cliDefault,
                        selected: isChosen && choice.model.isEmpty
                    ) {
                        choose(ModelChoice(agent: shown.agent, model: "", effort: "", account: shown.account), true)
                    } icon: { EmptyView() }
                }
                if shown.agent == .pi { localRows }
                ForEach(list.filter { !$0.more }, id: \.id, content: modelRow)
                let more = list.filter(\.more)
                if !more.isEmpty {
                    PickerTitle(text: "More").padding(.top, AitvarasTokens.Space.sm)
                    ForEach(more, id: \.id, content: modelRow)
                }
                // A newer model this device can't offer, and why (#637).
                ForEach(notes[shown.agent] ?? [], id: \.self) { text in
                    note(text)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, AitvarasTokens.Space.sm)
                        .padding(.top, AitvarasTokens.Space.xs)
                }
            }
            line
            column("Effort", width: Self.effortWidth - localExtra) {
                if let picked, !picked.efforts.isEmpty {
                    let current = choice.shownEffort(in: list)
                    ForEach(Array(picked.efforts.enumerated()), id: \.element) { index, effort in
                        PickerRow(title: effort.capitalized, selected: effort == current) {
                            choose(
                                ModelChoice(
                                    agent: choice.agent, model: choice.model, effort: effort, account: choice.account),
                                true)
                        } icon: {
                            EffortBars(level: index + 1, of: picked.efforts.count, selected: effort == current)
                        } extra: {
                            if effort == picked.defaultEffort { note("Default") }
                        }
                    }
                } else {
                    note(picked == nil && isChosen && !choice.model.isEmpty && shown.agent != .pi ? "" : "No levels")
                        .padding(.horizontal, AitvarasTokens.Space.sm)
                        .frame(minHeight: AitvarasTokens.Control.heightMd)
                }
            }
        }
    }

    /// The models under the names of their servers.
    @ViewBuilder private var localRows: some View {
        ForEach(local?.servers ?? []) { server in
            PickerTitle(text: server.name)
            if let line = LocalModels.note(server) {
                quiet(line).help(server.problem ?? "")
            }
            ForEach(server.models, content: localRow)
        }
        if local?.servers?.isEmpty != false {
            quiet(local != nil && local?.servers == nil ? "Checking…" : "No local models found")
        }
        if local?.servers?.isEmpty == true {
            Button("Add Server…") {
                close()
                local?.addServer()
            }
            .buttonStyle(.aitvaras(.secondary, size: .sm))
            .padding(.horizontal, AitvarasTokens.Space.sm)
        }
    }

    private func quiet(_ text: String) -> some View {
        note(text)
            .padding(.horizontal, AitvarasTokens.Space.sm)
            .frame(minHeight: AitvarasTokens.Control.heightMd)
    }

    private func localRow(_ model: ServerModel) -> some View {
        let kept = restricted && !model.local
        let ending = kept ? RestrictedChat.label : LocalModels.ending(model)
        let under = kept ? nil : LocalModels.note(model)
        return PickerRow(
            title: model.id,
            detail: [model.id, kept ? RestrictedChat.reason : ending, model.local ? nil : "Counts as cloud"]
                .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ". "),
            note: under, noteWidth: nil, titleLines: 3,
            selected: isChosen && choice.model == model.choice,
            trailing: ending.isEmpty ? nil : AnyView(note(ending).monospacedDigit().fixedSize())
        ) {
            choose(ModelChoice(agent: .pi, model: model.choice, effort: ""), true)
            browsing = nil
        } icon: {
            EmptyView()
        } extra: {
            if !model.local {
                Image(systemName: "cloud")
                    .font(.aitvaras(.caption))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
        }
        .disabled(model.unusable != nil || kept)
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(.aitvaras(.caption))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
    }

    /// Between two columns, as tall as the panel.
    private var line: some View {
        AitvarasTokens.Color.Line.separator
            .frame(width: Self.lineWidth)
            .padding(.horizontal, PickerMetrics.inset)
    }

    private func agentRow(_ item: AgentOption) -> some View {
        let kept = restricted && item.agent != .pi
        let session = kept ? nil : switching[item.id]
        let readings = kept ? [] : usage[item.id] ?? []
        let spoken = readings.map { "\($0.name) \($0.text)" }.joined(separator: ", ")
        let problem = kept ? RestrictedChat.label : problems[item.id]
        let detail = [kept ? RestrictedChat.reason : problem, session?.full, spoken.isEmpty ? nil : "Used: \(spoken)"].compactMap { $0 }
        // What stops it comes before what it has used.
        let trailing: AnyView? = if let problem {
            AnyView(note(problem))
        } else if !readings.isEmpty {
            AnyView(MiniUsageCapsule(readings: readings, width: Self.usageWidth, height: Self.usageHeight)
                .accessibilityHidden(true))
        } else {
            nil
        }
        return PickerRow(
            title: item.title, detail: detail.isEmpty ? nil : detail.joined(separator: ". "),
            selected: item == shown, opens: true, trailing: trailing
        ) {
            browsing = item.id
        } icon: {
            PickerMark(symbol: item.agent == .pi ? local?.symbol ?? "cpu" : item.agent.symbol, selected: item == shown)
        } extra: {
            // What switching to it does: "12 new", "Up to date", "New here".
            if let session { note(session.short) }
        }
        .disabled(kept)
    }

    private func modelRow(_ model: ChatModel) -> some View {
        let size = sizes[shown.agent]?[model.id].map(ContextSizes.text)
        return PickerRow(
            title: model.name,
            detail: [model.description, size.map { "\($0) tokens of context" }].compactMap { $0 }
                .filter { !$0.isEmpty }.joined(separator: ". "),
            selected: isChosen && list.holding(choice.model)?.id == model.id,
            trailing: size.map { AnyView(note($0).monospacedDigit()) }
        ) {
            let base = isChosen
                ? choice : ModelChoice(agent: shown.agent, model: "", effort: "", account: shown.account)
            choose(base.with(model: model), model.efforts.isEmpty)
            browsing = nil
        } icon: {
            EmptyView()
        } extra: {
            if model.isDefault { note("Default") }
        }
    }

    private func column(_ title: String, width: CGFloat, @ViewBuilder rows: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: PickerMetrics.gap) {
            PickerTitle(text: title)
            ScrollView {
                VStack(alignment: .leading, spacing: PickerMetrics.gap) { rows() }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: Self.rows * AitvarasTokens.Control.heightMd + (Self.rows - 1) * PickerMetrics.gap)
        }
        .frame(width: width, alignment: .topLeading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }
}

/// An effort level as bars, more of them filled the higher it is.
struct EffortBars: View {
    let level: Int
    let of: Int
    var selected = false

    var body: some View {
        HStack(alignment: .bottom, spacing: 2) {
            ForEach(1...max(of, 1), id: \.self) { bar in
                Capsule()
                    .fill(bar <= level ? filled : AnyShapeStyle(AitvarasTokens.Color.Fill.pressed))
                    .frame(width: 3, height: 3 + 8 * CGFloat(bar) / CGFloat(max(of, 1)))
            }
        }
        .frame(width: PickerMetrics.mark)
        .accessibilityHidden(true)
    }

    private var filled: AnyShapeStyle {
        AnyShapeStyle(selected ? AitvarasTokens.Color.Text.primary : AitvarasTokens.Color.Text.secondary)
    }
}

extension [ChatModel] {
    /// The model a stored value means: a chat holds a model's id, a default
    /// in the settings the name its CLI offers the newest of a kind under
    /// (#637), which is another model after an update.
    func holding(_ value: String) -> ChatModel? {
        first { $0.id == value } ?? first { $0.kind == value }
    }
}
