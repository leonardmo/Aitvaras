import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The draft stays editable until the owner records this particular Start.
struct WorkerStartCard: View {
    let card: WorkerCard
    var count: () -> String?
    let decide: (WorkerEdit?) async throws -> Void
    @State private var edit: WorkerEdit
    @State private var submitting = false
    @State private var error: String?

    init(
        card: WorkerCard, count: @escaping () -> String? = { nil },
        decide: @escaping (WorkerEdit?) async throws -> Void
    ) {
        self.card = card
        self.count = count
        self.decide = decide
        _edit = State(initialValue: card.edit)
    }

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

    private func label(_ choice: WorkerChoice) -> String {
        let agent = choice.agent == .codex ? "Codex" : "Claude Code"
        let effort = choice.effort.isEmpty ? "" : " \(choice.effort.capitalized)"
        let offline = choice.online ? "" : " (offline)"
        let device = Self.deviceLabel(choice, among: card.choices)
        return "\(agent) \(choice.model)\(effort) on \(device)\(offline)"
    }

    private var title: String {
        switch card.state {
        case .draft: "Start an independent worker?"
        case .waiting: "Waiting for the worker device"
        case .starting: "Starting worker…"
        case .started: "Worker started"
        case .failed: "Worker unavailable. Ask for a new proposal."
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            HStack {
                Text(title).font(.headline)
                if let count = count() { WaitingCount(text: count) }
                Spacer()
                if card.state != .starting {
                    Button(card.state == .started || card.state == .failed ? "Dismiss" : "Cancel") {
                        submit(nil)
                    }
                }
                if card.state == .draft {
                    Button("Start") { submit(edit) }
                        .buttonStyle(.aitvaras(.primary))
                        .disabled(edit.brief.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                  || !card.choices.indices.contains(Int(edit.choice)))
                }
            }
            if card.state == .draft {
                ScrollView {
                    VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                        Text(verbatim: card.reason).foregroundStyle(.secondary)
                        TextField("Worker brief", text: $edit.brief, axis: .vertical)
                            .lineLimit(2...6)
                            .textFieldStyle(.roundedBorder)
                        Picker("Run on", selection: $edit.choice) {
                            ForEach(card.choices.indices, id: \.self) { i in
                                Text(verbatim: label(card.choices[i])).tag(UInt32(i))
                            }
                        }
                        .onChange(of: edit.choice) {
                            if !canUseWorktree { edit.worktree = false }
                        }
                        HStack {
                            Picker("Permissions", selection: $edit.mode) {
                                Text("Ask").tag(ChatMode.ask)
                                if card.allowAuto { Text("Auto").tag(ChatMode.auto) }
                            }
                            if canUseWorktree {
                                Toggle("Own worktree", isOn: $edit.worktree)
                            }
                        }
                        Label("Start connects this chat and the worker for two-way messages.",
                              systemImage: "bubble.left.and.bubble.right")
                            .font(.callout)
                    }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: 210)
            } else if card.choices.indices.contains(Int(card.edit.choice)) {
                Text(verbatim: label(card.choices[Int(card.edit.choice)]))
                    .foregroundStyle(.secondary)
            }
            if let error { Text(verbatim: error).foregroundStyle(.red) }
        }
        .disabled(submitting)
        .padding(AitvarasTokens.Space.md)
        .background(.quaternary, in: RoundedRectangle(cornerRadius: 12))
    }

    private var canUseWorktree: Bool {
        card.choices.indices.contains(Int(edit.choice)) && card.choices[Int(edit.choice)].worktrees
    }

    private func submit(_ value: WorkerEdit?) {
        guard !submitting else { return }
        submitting = true
        error = nil
        Task {
            defer { submitting = false }
            do { try await decide(value) }
            catch { self.error = error.localizedDescription }
        }
    }
}
