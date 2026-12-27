import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the app says about local models (local-models.md, "Warnings"). It
/// only informs: no message and no running turn waits for any of it.
enum LocalModelWarnings {
    static let first = "Models can follow instructions hidden in web pages, mails and files, "
        + "and weaker ones do it more often."

    /// The permanent line under a mode's name. Ask has none.
    static func line(_ mode: ChatMode, outside: Bool) -> String? {
        switch mode {
        case .ask: nil
        case .auto: "Asks more here, such as before commands you haven't allowed. Text it reads can mislead it."
        case .fullAccess:
            outside
                ? "No sandbox limits it. Text it reads can mislead it."
                : "Only the sandbox limits it. Text it reads can mislead it."
        }
    }

    /// What the user is asked before a mode changes.
    enum Question: Identifiable {
        case fullAccess, leaveSandbox

        var id: Self { self }

        var title: String {
            switch self {
            case .fullAccess: "Use Full access?"
            case .leaveSandbox: "Let this chat leave the sandbox?"
            }
        }

        /// `device` is the one that runs the chat, as in the middle of a
        /// sentence.
        func message(device: String) -> String {
            switch self {
            case .fullAccess:
                "The chat stops asking before it runs commands, edits files or uses tools. "
                    + "\(LocalModelWarnings.first) The sandbox stays on."
            case .leaveSandbox:
                "It can then read, change and delete everything your account can on \(device), other projects "
                    + "and saved logins included, and send it anywhere, without asking. This ends with Full access."
            }
        }
    }
}

/// The first of them, on top of the editor until the user has read it.
struct LocalModelNotice: View {
    let read: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
            Text(LocalModelWarnings.first)
                .font(.aitvaras(.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button("Got It", action: read).buttonStyle(.aitvaras(.plain, size: .sm))
        }
    }
}

/// On top of the editor while the chat's CLI names a newer model of the
/// kind the chat follows (#637; composer.md, "Newer model").
struct NewerModelNotice: View {
    /// The newer model's name, and the chat's own.
    let newer: String
    let current: String
    let switchTo: () -> Void
    let keep: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
            Text("\(newer) is available.")
                .font(.aitvaras(.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .lineLimit(1)
            Spacer(minLength: 0)
            Button("Keep \(current)", action: keep).buttonStyle(.aitvaras(.plain, size: .sm))
            Button("Switch to \(newer)", action: switchTo).buttonStyle(.aitvaras(.secondary, size: .sm))
        }
    }
}
