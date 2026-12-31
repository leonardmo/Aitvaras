import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What a start card or its resolved line says, the same in every app
/// (design/turns.json, "starts").
struct SubchatStart {
    let card: WorkerCard
    /// The subchat's title, once its chat is in the list.
    var subchat: String?

    enum Action: String { case cancel = "Cancel", open = "Open", dismiss = "Dismiss" }

    var waits: Bool { card.state == .draft }

    private var device: String {
        choice.map { WorkerStartCard.deviceLabel($0, among: card.choices) } ?? "its device"
    }

    var choice: WorkerChoice? {
        card.choices.indices.contains(Int(card.edit.choice)) ? card.choices[Int(card.edit.choice)] : nil
    }

    var title: String {
        switch card.state {
        case .draft: "Start a subchat?"
        case .waiting: "Waiting for \(device)"
        case .starting: "Starting on \(device)"
        case .started: subchat.map { "Started: \($0)" } ?? "Started a subchat"
        case .failed: "Couldn't start. Its device, account or model may no longer be available"
        }
    }

    var action: Action? {
        switch card.state {
        case .draft, .starting: nil
        case .waiting: .cancel
        case .started: .open
        case .failed: .dismiss
        }
    }
}

/// "Start a subchat?": the draft stays editable until the user presses Start,
/// which counts for this one subchat only.
struct WorkerStartCard: View {
    let card: WorkerCard
    var count: () -> String?
    /// The subchat's title, once its chat is in the list.
    var subchat: String?
    /// What a device says about its agents, by the device's id.
    var offer: (String) -> StartOffer
    let open: () -> Void
    let decide: (WorkerEdit?) async throws -> Void
    @State private var edit: WorkerEdit
    @State private var submitting = false
    @State private var error: String?

    init(
        card: WorkerCard, count: @escaping () -> String? = { nil }, subchat: String? = nil,
        offer: @escaping (String) -> StartOffer = { _ in StartOffer() }, open: @escaping () -> Void = {},
        decide: @escaping (WorkerEdit?) async throws -> Void
    ) {
        self.card = card
        self.count = count
        self.subchat = subchat
        self.offer = offer
        self.open = open
        self.decide = decide
        _edit = State(initialValue: card.edit)
    }

    /// The core takes no longer brief.
    static let briefLimit = 8192

    static func deviceLabel(_ choice: WorkerChoice, among choices: [WorkerChoice]) -> String {
        let others = choices.filter { $0.name == choice.name && $0.device != choice.device }
        guard !others.isEmpty else { return choice.name }
        var length = 6
        while length < choice.device.count && others.contains(where: {
            $0.device.prefix(length) == choice.device.prefix(length)
        }) {
            length += 1
        }
        return "\(choice.name) (\(choice.device.prefix(length)))"
    }

    private var start: SubchatStart { SubchatStart(card: card, subchat: subchat) }

    var body: some View {
        if card.state == .draft { draft } else { resolved }
    }

    // MARK: Started, waiting or failed

    private var resolved: some View {
        let start = start
        return VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: symbol)
                    .foregroundStyle(
                        card.state == .failed ? AitvarasTokens.Color.State.failed : AitvarasTokens.Color.Text.secondary)
                    .frame(width: AitvarasTokens.Icon.frameSm)
                    .accessibilityHidden(true)
                Text(verbatim: start.title).fixedSize(horizontal: false, vertical: true)
                if let action = start.action {
                    Button(action.rawValue) { if action == .open { open() } else { submit(nil) } }
                        .buttonStyle(.aitvaras(.plain, size: .sm))
                }
                Spacer(minLength: 0)
            }
            if card.state != .started, let choice = start.choice {
                Text(verbatim: label(choice))
                    .padding(.leading, AitvarasTokens.Icon.frameSm + AitvarasTokens.Space.sm)
            }
            problem
        }
        .font(.system(size: AitvarasTokens.Text.footnote))
        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        .disabled(submitting)
        .accessibilityElement(children: .contain)
    }

    private var symbol: String {
        switch card.state {
        case .draft, .waiting: "clock"
        case .starting: "arrow.up.circle"
        case .started: "checkmark"
        case .failed: "exclamationmark.circle"
        }
    }

    /// The words of the Model chip: "Opus 5.6 · Work, High".
    private func label(_ choice: WorkerChoice) -> String {
        let there = offer(choice.device)
        let name = choice.agent == .pi
            ? localModel(choice: choice.model, servers: there.local?.servers).name
            : picked(choice, in: there).shown(in: there.models(of: choice)).name
        let named = [name, choice.accountName].compactMap { $0 }.joined(separator: " · ")
        return [named, choice.effort.capitalized].filter { !$0.isEmpty }.joined(separator: ", ")
    }

    // MARK: The question

    private var draft: some View {
        VStack(alignment: .leading, spacing: 0) {
            CardHead(
                symbol: "bubble.left.and.bubble.right", title: start.title,
                subtitle: card.reason.isEmpty ? nil : card.reason, tone: .needsYou, count: count())
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                TextField("What the subchat should do", text: $edit.brief, axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(2...10)
                    .font(.system(size: AitvarasTokens.Text.body))
                    .padding(AitvarasTokens.Space.md)
                    .background(
                        AitvarasTokens.Color.Surface.cardWell,
                        in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
                    .accessibilityLabel("What the subchat should do")
                FlowLayout(spacing: AitvarasTokens.Space.s) { chips }
                if let note = choice?.accountNote {
                    Text(verbatim: note)
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if edit.brief.utf8.count > Self.briefLimit {
                    Text("This text is too long for a subchat. Shorten it to start.")
                        .foregroundStyle(AitvarasTokens.Color.Risk.text)
                } else if choice?.online == false {
                    Text("\(choice?.name ?? "The device") is offline. The subchat starts when it is back.")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                problem
            }
            .font(.system(size: AitvarasTokens.Text.footnote))
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.bottom, 14)
            CardLine()
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer(minLength: 0)
                Button("Don't start") { submit(nil) }.buttonStyle(.aitvaras(.secondary))
                Button("Start") { submit(edit) }.buttonStyle(.aitvaras(.primary)).disabled(!canStart)
            }
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.vertical, 10)
        }
        .disabled(submitting)
        .background { CardSurface(tone: .needsYou) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Needs you: \(start.title)")
    }

    @ViewBuilder private var problem: some View {
        if let error { Text(verbatim: error).foregroundStyle(AitvarasTokens.Color.Risk.text) }
    }

    private var canStart: Bool {
        !edit.brief.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && edit.brief.utf8.count <= Self.briefLimit && choice != nil
    }

    private var choice: WorkerChoice? {
        card.choices.indices.contains(Int(edit.choice)) ? card.choices[Int(edit.choice)] : nil
    }

    @ViewBuilder private var chips: some View {
        let picks = StartPicks(choices: card.choices)
        if let choice {
            picker("Runs on", Self.deviceLabel(choice, among: card.choices), "server.rack", picks.devices().map { at in
                let other = card.choices[at]
                return PickerOption(
                    id: other.device, symbol: "server.rack", title: Self.deviceLabel(other, among: card.choices),
                    detail: other.online ? "Online" : "Offline", note: other.online ? nil : "Offline",
                    selected: other.device == choice.device
                ) { pick(picks.move(Int(edit.choice), to: other.device)) }
            })
            let there = offer(choice.device).limited(to: card.choices.filter { $0.device == choice.device })
            ModelChip(
                choice: picked(choice, in: there), models: there.models, agents: there.agents, accounts: there.accounts,
                accountName: choice.accountName, usage: there.usage, problems: there.problems, sizes: there.sizes,
                local: there.local
            ) { pick(picks.index(of: $0, on: choice.device) ?? Int(edit.choice)) }
            picker("Permissions", edit.mode.title, edit.mode.symbol, [ChatMode.ask, .auto].map { mode in
                let allowed = mode == .ask || card.allowAuto
                return PickerOption(
                    id: mode.title, symbol: mode.symbol, title: mode.title, detail: mode.explanation,
                    note: allowed ? nil : ModeState.aboveParent(.ask), selected: mode == edit.mode, enabled: allowed
                ) { edit.mode = mode }
            })
            if choice.worktrees {
                Button { edit.worktree.toggle() } label: {
                    Chip(text: "Own worktree", symbol: "arrow.triangle.branch", tone: edit.worktree ? .on : .neutral)
                }
                .buttonStyle(.plain)
                .help(edit.worktree ? "Own worktree and branch" : "Works in the checkout")
                .accessibilityAddTraits(edit.worktree ? .isSelected : [])
            }
        }
    }

    private func picker(_ title: String, _ text: String, _ symbol: String, _ options: [PickerOption]) -> some View {
        ChipPicker(chip: Chip(text: text, symbol: symbol, opensMenu: true)) { close in
            PickerList(title: title, options: options.map { option in
                PickerOption(
                    id: option.id, symbol: option.symbol, title: option.title, detail: option.detail, note: option.note,
                    selected: option.selected, enabled: option.enabled
                ) {
                    option.action()
                    close()
                }
            })
        }
        .help(title)
        .accessibilityLabel("\(title): \(text)")
    }

    private func picked(_ choice: WorkerChoice, in offer: StartOffer) -> ModelChoice {
        let account = offer.account(of: choice)
        return ModelChoice(
            agent: choice.agent, model: choice.model, effort: choice.effort,
            account: account == choice.agent.backend ? nil : account)
    }

    private func pick(_ index: Int) {
        edit.choice = UInt32(index)
        if choice?.worktrees != true { edit.worktree = false }
    }

    private func submit(_ value: WorkerEdit?) {
        guard !submitting else { return }
        submitting = true
        error = nil
        Task {
            defer { submitting = false }
            do { try await decide(value) }
            catch { self.error = AppSession.describe(error) }
        }
    }
}

/// The core offers whole choices (device, agent, account, model and effort); the card
/// asks for them one at a time. All of these are indices into the choices.
struct StartPicks {
    let choices: [WorkerChoice]

    /// The first choice of each device.
    func devices() -> [Int] {
        var seen: Set<String> = []
        return choices.indices.filter { seen.insert(choices[$0].device).inserted }
    }

    /// What the picker chose, with its effort where that is offered. An older
    /// device's choices name no account.
    func index(of picked: ModelChoice, on device: String) -> Int? {
        let there = choices.indices.filter {
            choices[$0].device == device && choices[$0].agent == picked.agent && choices[$0].model == picked.model
                && choices[$0].account ?? picked.backend == picked.backend
        }
        return there.first { choices[$0].effort == picked.effort } ?? there.first
    }

    /// The same on another device as far as it has it: the account of that
    /// name, then the model with its effort, else the model, else the agent.
    func move(_ from: Int, to device: String) -> Int {
        guard choices.indices.contains(from) else { return 0 }
        let old = choices[from]
        let all = choices.indices.filter { choices[$0].device == device }
        let name = old.accountName?.lowercased()
        let same = all.filter { name != nil && choices[$0].agent == old.agent && choices[$0].accountName?.lowercased() == name }
        let there = same.isEmpty ? all : same
        return there.first { choices[$0].agent == old.agent && choices[$0].model == old.model && choices[$0].effort == old.effort }
            ?? there.first { choices[$0].agent == old.agent && choices[$0].model == old.model }
            ?? there.first { choices[$0].agent == old.agent } ?? there.first ?? from
    }
}
