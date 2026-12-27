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
        case .failed: "Couldn't start. Its device, agent or model may no longer be available"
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
    /// A model's name where its device has told it; else its ID.
    var modelName: (WorkerChoice) -> String?
    let open: () -> Void
    let decide: (WorkerEdit?) async throws -> Void
    @State private var edit: WorkerEdit
    @State private var submitting = false
    @State private var error: String?

    init(
        card: WorkerCard, count: @escaping () -> String? = { nil }, subchat: String? = nil,
        modelName: @escaping (WorkerChoice) -> String? = { _ in nil }, open: @escaping () -> Void = {},
        decide: @escaping (WorkerEdit?) async throws -> Void
    ) {
        self.card = card
        self.count = count
        self.subchat = subchat
        self.modelName = modelName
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

    private func label(_ choice: WorkerChoice) -> String {
        [agentAndModel(choice), choice.effort.capitalized].filter { !$0.isEmpty }.joined(separator: ", ")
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
            picker("Agent and model", agentAndModel(choice), choice.agent.symbol, picks.models(on: choice.device).map { at in
                let other = card.choices[at]
                return PickerOption(
                    id: "\(other.agent.title) \(other.model)", symbol: other.agent.symbol, title: agentAndModel(other),
                    detail: other.model, selected: other.agent == choice.agent && other.model == choice.model
                ) { pick(at) }
            })
            let efforts = picks.efforts(like: choice)
            if efforts.count > 1 {
                picker("Effort", choice.effort.capitalized, "gauge.with.dots.needle.50percent", efforts.map { at in
                    let effort = card.choices[at].effort
                    return PickerOption(
                        id: effort, symbol: "gauge.with.dots.needle.50percent", title: effort.capitalized, detail: "",
                        selected: effort == choice.effort
                    ) { pick(at) }
                })
            }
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

    private func agentAndModel(_ choice: WorkerChoice) -> String {
        "\(choice.agent == .pi ? "Local" : choice.agent.title), \(modelName(choice) ?? choice.model)"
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

/// The core offers whole choices (device, agent, model and effort); the card
/// asks for them one at a time. All of these are indices into the choices.
struct StartPicks {
    let choices: [WorkerChoice]

    /// The first choice of each device.
    func devices() -> [Int] { firsts { $0.device } }

    /// The first choice of each agent and model there.
    func models(on device: String) -> [Int] {
        firsts(where: { $0.device == device }) { [$0.agent.title, $0.model] }
    }

    func efforts(like choice: WorkerChoice) -> [Int] {
        firsts(where: { $0.device == choice.device && $0.agent == choice.agent && $0.model == choice.model }) { $0.effort }
    }

    /// The same on another device as far as it has it: the model with its
    /// effort, else the model, else the agent.
    func move(_ from: Int, to device: String) -> Int {
        guard choices.indices.contains(from) else { return 0 }
        let old = choices[from]
        let there = choices.indices.filter { choices[$0].device == device }
        return there.first { choices[$0].agent == old.agent && choices[$0].model == old.model && choices[$0].effort == old.effort }
            ?? there.first { choices[$0].agent == old.agent && choices[$0].model == old.model }
            ?? there.first { choices[$0].agent == old.agent } ?? there.first ?? from
    }

    private func firsts<Key: Hashable>(
        where fits: (WorkerChoice) -> Bool = { _ in true }, _ key: (WorkerChoice) -> Key
    ) -> [Int] {
        var seen: Set<Key> = []
        return choices.indices.filter { fits(choices[$0]) && seen.insert(key(choices[$0])).inserted }
    }
}
