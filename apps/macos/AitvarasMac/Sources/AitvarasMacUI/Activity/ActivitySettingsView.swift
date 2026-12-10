import AitvarasCore
import SwiftUI

struct ActivitySettingsView: View {
    let session: AppSession

    @State private var days: UInt32 = 30
    @State private var confirmation: Confirmation?
    @State private var answering = false
    @State private var clearing = false
    @State private var feedback: String?
    @State private var alwaysAnimate = Motion.alwaysAnimate

    private struct Confirmation {
        let cardId: String
        let summary: String
    }

    var body: some View {
        Form {
            Section("Motion") {
                Toggle("Play animations even with Reduce Motion", isOn: $alwaysAnimate)
                    .onChange(of: alwaysAnimate) { _, on in Motion.alwaysAnimate = on }
                Text("With Reduce Motion on in System Settings, the chat still fades text in but doesn't glide. This brings the gliding back on this Mac.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Activity") {
                Picker("Clear entries older than", selection: $days) {
                    ForEach([7, 30, 90, 365] as [UInt32], id: \.self) { age in
                        Text("\(age) days").tag(age)
                    }
                }
                .disabled(clearing)
                Button("Clear Older Entries…", role: .destructive) {
                    requestClear(days: days)
                }
                .disabled(clearing)
                if let card = confirmation {
                    Text(card.summary)
                    HStack {
                        Button("Cancel") {
                            answer(card, approved: false)
                        }
                        Button("Clear Entries", role: .destructive) {
                            answer(card, approved: true)
                        }
                    }
                    .disabled(answering)
                }
                if let feedback {
                    Text(feedback)
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 440, height: 340)
    }

    private func requestClear(days: UInt32) {
        clearing = true
        feedback = nil
        let listener = ActivityClearDialog { cardId, summary in
            confirmation = Confirmation(cardId: cardId, summary: summary)
        }
        Task {
            defer {
                clearing = false
                confirmation = nil
            }
            do {
                guard let removed = try await session.clearActivity(days: days, listener: listener)
                else { return }
                switch removed {
                case 0: feedback = "No entries were old enough to clear."
                case 1: feedback = "Cleared 1 entry."
                default: feedback = "Cleared \(removed.formatted()) entries."
                }
            } catch {
                feedback = AppSession.describe(error)
            }
        }
    }

    private func answer(_ card: Confirmation, approved: Bool) {
        answering = true
        feedback = nil
        Task {
            defer { answering = false }
            do {
                if approved {
                    try await session.core.approve(cardId: card.cardId, forProject: false)
                } else {
                    try await session.core.deny(cardId: card.cardId, reason: nil)
                }
                confirmation = nil
            } catch {
                feedback = AppSession.describe(error)
            }
        }
    }
}

private final class ActivityClearDialog: ActivityClearListener {
    let present: @MainActor @Sendable (String, String) -> Void

    init(present: @escaping @MainActor @Sendable (String, String) -> Void) {
        self.present = present
    }

    func confirm(cardId: String, summary: String) {
        Task { @MainActor in present(cardId, summary) }
    }
}
