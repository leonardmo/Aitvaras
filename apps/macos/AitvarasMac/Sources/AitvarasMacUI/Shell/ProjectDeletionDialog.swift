import AitvarasCore
import AitvarasTokens
import SwiftUI

struct ProjectDeletionCard: Identifiable {
    let id: String
    let project: String
    let name: String
    let memoryCount: UInt32

    var memoryMessage: String {
        switch memoryCount {
        case 0: "No memories will move to Trash."
        case 1: "1 memory will move to Trash."
        default: "\(memoryCount.formatted()) memories will move to Trash."
        }
    }
}

struct ProjectDeletionDialog: View {
    /// Of every dialog that asks before something is gone.
    static let width: CGFloat = 380

    let card: ProjectDeletionCard
    let answering: Bool
    let answer: (Bool) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            Text("Delete “\(card.name)”?").font(.headline)
            Text(card.memoryMessage)
            Text("Your project folders and files stay on their devices.")
            HStack {
                Spacer()
                Button("Cancel") { answer(false) }
                    .keyboardShortcut(.cancelAction)
                Button("Delete Project", role: .destructive) { answer(true) }
            }
            .disabled(answering)
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: ProjectDeletionDialog.width)
        .interactiveDismissDisabled()
    }
}

final class ProjectDeletionCallback: ProjectDeletionListener {
    let present: @MainActor @Sendable (String, String, UInt32) -> Void

    init(present: @escaping @MainActor @Sendable (String, String, UInt32) -> Void) {
        self.present = present
    }

    func confirm(cardId: String, projectName: String, memoryCount: UInt32) {
        Task { @MainActor in present(cardId, projectName, memoryCount) }
    }
}

extension AppSession {
    func requestProjectDeletion(_ project: ProjectRow) {
        guard !closingProjectDeletion, !requestingProjectDeletion else { return }
        guard chats(in: project.id).isEmpty else {
            lastError = "This project still has chats."
            return
        }
        requestingProjectDeletion = true
        let listener = ProjectDeletionCallback { [weak self] id, name, count in
            guard let self else { return }
            if closingProjectDeletion {
                Task { try? await core.deny(cardId: id, reason: nil) }
            } else {
                projectDeletion = ProjectDeletionCard(id: id, project: project.id, name: name, memoryCount: count)
            }
        }
        Task {
            defer {
                projectDeletion = nil
                requestingProjectDeletion = false
            }
            do {
                _ = try await core.deleteProject(projectId: project.id, listener: listener)
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    func answerProjectDeletion(_ card: ProjectDeletionCard, approve: Bool) {
        guard projectDeletion?.id == card.id, !answeringProjectDeletion else { return }
        answeringProjectDeletion = true
        Task {
            defer { answeringProjectDeletion = false }
            do {
                if approve && chats(in: card.project).isEmpty {
                    try await core.approve(cardId: card.id, forProject: false)
                } else {
                    try await core.deny(cardId: card.id, reason: nil)
                    if approve { lastError = "This project still has chats." }
                }
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    func closeProjectDeletion() async {
        closingProjectDeletion = true
        if let card = projectDeletion {
            try? await core.deny(cardId: card.id, reason: nil)
        }
    }
}
