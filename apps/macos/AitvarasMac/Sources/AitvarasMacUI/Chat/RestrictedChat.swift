import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the app says about a restricted chat (local-models.md, "Restricted
/// chats"): it contains something from a sensitive memory, so only local
/// models may read it until the user allows more.
enum RestrictedChat {
    static let label = "Local models only"
    static let reason = "This chat contains something from a sensitive memory"
    static let question = "Let cloud models read this chat?"
    static let warning = "It contains something from a sensitive memory. Cloud models may then get its text. "
        + "If web access was off only because of this, it comes back. "
        + "The next sensitive memory restricts the chat again."
    static let allow = "Allow Cloud Models"

    /// The core lifts the mark only between turns, and not while the chat moves.
    static func canLift(_ chat: ChatSummary) -> Bool {
        chat.restricted && ![.running, .needsYou, .moving].contains(chat.state)
    }

    static func help(canLift: Bool, copy: Bool) -> String {
        let why = "\(reason), so only local models may read it."
        return canLift || copy ? why : "\(why) You can change this once the turn has ended."
    }
}

/// The header's sign. A press asks whether cloud models may read the chat.
struct RestrictedBadge: View {
    let canLift: Bool
    /// `nil` on a copy: the device that runs the chat decides.
    var lift: (() -> Void)?
    @State private var asking = false

    var body: some View {
        Button { asking = true } label: {
            Chip(text: RestrictedChat.label, symbol: "lock", small: true)
        }
        .buttonStyle(.plain)
        .disabled(!canLift || lift == nil)
        .help(RestrictedChat.help(canLift: canLift, copy: lift == nil))
        .restrictedQuestion(isPresented: $asking, canLift: canLift) { lift?() }
    }
}

extension AppSession {
    /// Lifts the open chat's mark; `nil` on a copy, which is an open chat too.
    var liftOpenChat: (() -> Void)? {
        guard let chat = openChat, !chat.isMirror else { return nil }
        return { self.liftRestriction(chat.id, on: chat.place) }
    }
}

extension View {
    func restrictedQuestion(isPresented: Binding<Bool>, canLift: Bool, lift: @escaping () -> Void) -> some View {
        confirmationDialog(RestrictedChat.question, isPresented: isPresented) {
            Button(RestrictedChat.allow, role: .destructive, action: lift)
        } message: {
            Text(RestrictedChat.warning)
        }
        // A turn started meanwhile, or another device lifted it.
        .onChange(of: canLift) { _, can in
            if !can { isPresented.wrappedValue = false }
        }
    }
}
