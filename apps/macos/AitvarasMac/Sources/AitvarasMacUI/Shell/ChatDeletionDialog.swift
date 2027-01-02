import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the dialog says before a chat is deleted, as the chat and its device
/// are now (launch-and-notices.md, "Before something can't be undone").
struct ChatDeletion: Equatable {
    let title: String
    let lost: String
    /// Why it can't be deleted now, or what else happens.
    var note: String?
    let action: String
    /// Whether the user answers that a working chat is stopped first.
    let stops: Bool
    let possible: Bool

    /// `away`: why its device can't be reached. `device`: "this Mac" or its name.
    /// `command`: one the user started still runs in the chat.
    init(name: String, state: ChatState, device: String, away: String?, subchats: Bool, command: Bool = false) {
        title = "Delete “\(name)”?"
        let kept = subchats ? " Its subchats stay." : ""
        lost = "Its messages and attached files are deleted on \(device), and every copy with them.\(kept)"
        stops = state == .running || state == .needsYou
        action = stops && away == nil ? "Stop and Delete" : "Delete"
        possible = away == nil && state != .moving
        if let away {
            note = "\(away), so the chat can't be deleted now."
        } else if state == .moving {
            note = "It is moving to another device. You can delete it once it has moved."
        } else {
            let ends = (stops ? ["It is still working and is stopped first."] : [])
                + (command ? ["The command that still runs in it is stopped too."] : [])
            note = ends.isEmpty ? nil : ends.joined(separator: " ")
        }
    }
}

struct ChatDeletionDialog: View {
    let deletion: ChatDeletion
    let cancel: () -> Void
    let delete: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            Text(deletion.title).font(.headline)
            Text(deletion.lost)
            if let note = deletion.note { Text(note) }
            HStack {
                Spacer()
                Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
                Button(deletion.action, role: .destructive, action: delete)
                    .buttonStyle(.borderedProminent)
                    .tint(AitvarasTokens.Color.Accent.destructiveFill)
                    .disabled(!deletion.possible)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(AitvarasTokens.Space.xl)
        .frame(width: ProjectDeletionDialog.width)
    }
}

extension AppSession {
    /// What the dialog for `chat` says now; nil once the chat is gone.
    func deletion(of chat: PlacedChat) -> ChatDeletion? {
        let id = chat.chat.id
        let live = summary(of: id, on: chat.place)
        guard let now = live ?? mirror(id)?.chat else { return nil }
        var away: String?
        if let device = chat.place.deviceId {
            let paired = self.device(device)
            if paired?.isCurrent != true || live == nil {
                away = paired?.awayNote ?? "\(ownerName(ofDevice: device)) is offline"
            }
        }
        return ChatDeletion(
            name: now.title, state: now.state,
            device: chat.place.deviceId.map(ownerName(ofDevice:)) ?? nameInSentence(of: chat.place), away: away,
            subchats: chats(in: now.projectId).contains { $0.chat.parent == id },
            command: commands(on: chat.place)?.running(in: id) != nil)
    }

    /// The user's answer in the dialog: the chat's device deletes it, with its
    /// copies everywhere. Whoever looked at it gets a new chat in its project.
    func delete(_ chat: PlacedChat, stop: Bool) async {
        chatDeletion = nil
        guard let target = target(chat.place) else { return }
        do {
            try await target.deleteChat(chat: chat.chat.id, stop: stop)
        } catch {
            lastError = Self.describe(error)
            return
        }
        switch selection {
        case .chat(chat.chat.id, _), .mirror(chat.chat.id):
            select(.newChat(project: chat.chat.projectId))
        default: break
        }
    }
}
