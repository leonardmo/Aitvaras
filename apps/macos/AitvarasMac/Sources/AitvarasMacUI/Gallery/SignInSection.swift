import AitvarasCore
import AitvarasTokens
import SwiftUI

/// An agent's row on a device's page, from signed out to signed in: every
/// step of the sign-in stays in it.
struct SignInSection: View {
    var body: some View {
        SettingsGroup(title: "Agents") {
            row("Claude Code", .signedIn, hint: "Version 2.1.0")
            row("Claude Code (Work)", .signedOut)
            row("Codex", .unknown)
            row("Codex (API)", .apiKey, hint: "Signed in with an API key. Sign In switches to your subscription.")
        }
        SettingsGroup(title: "On Home server, waiting for your OK, then the site") {
            row("Codex", .signedOut, AccountSignIn(login: login(.approval)))
            row("Claude Code", .signedOut, AccountSignIn(login: login(.starting, title: "Claude Code")))
            row("Claude Code (Work)", .signedOut, AccountSignIn(login: login(.waiting, relays: true)))
            row("Codex (Work)", .signedOut, AccountSignIn(login: login(.waiting, code: "WDJB-MJHT")))
        }
        SettingsGroup(title: "What can go wrong") {
            row("Claude Code", .signedOut, AccountSignIn(login: login(.waiting, relays: true)),
                relayProblem: "Port 49152 is taken on this Mac.")
            row("Claude Code (Work)", .signedOut, AccountSignIn(problem: "The sign-in took too long. Start it again."))
            row("Codex", .signedOut, AccountSignIn(problem: "Home server didn't answer."))
            row("Codex (Work)", .unknown,
                AccountSignIn(problem: "The sign-in couldn't be checked: Codex didn't answer.", checksAgain: true))
            row("Codex", .signedIn,
                AccountSignIn(problem: "Its models couldn't be read: Codex didn't answer in time.", checksAgain: true))
        }
    }

    private func row(
        _ title: String, _ state: SignInState, hint: String = "", _ signIn: AccountSignIn = AccountSignIn(),
        relayProblem: String? = nil
    ) -> some View {
        AccountRow(
            title: title, hint: hint, state: state, signIn: signIn, device: "Home server",
            relayProblem: relayProblem, now: GallerySample.now, actions: SignInActions(), approvable: true
        ) {
            Image(systemName: "ellipsis")
        } approval: {
            AskCard(
                content: CardContent(
                    request: RequestContent(
                        tool: "Sign in an agent CLI", title: "Sign in an agent CLI",
                        summary: "Sign in Codex on this device", detail: "", warnings: []),
                    place: "Home server",
                    buttons: [
                        RowButton(title: "Deny", kind: .normal) {}, RowButton(title: "Allow once", kind: .primary) {},
                    ]),
                inputs: CardInputs())
        }
    }

    private func login(_ stage: LoginStage, relays: Bool = false, title: String? = nil, code: String? = nil) -> LoginRow {
        LoginRow(
            id: "sample", cli: relays ? .claudeCode : .codex, title: title ?? (relays ? "Claude Code" : "Codex"), stage: stage,
            link: stage == .waiting ? "https://auth.example.com" : nil,
            linkHost: stage == .waiting ? "auth.example.com" : nil,
            fallbackLink: relays ? "https://auth.example.com/code" : nil, deviceCode: code, relaysCallback: relays,
            acceptsCode: relays, callbackPort: relays ? 49152 : nil, message: nil,
            expiresMs: UInt64((GallerySample.now.timeIntervalSince1970 + 9 * 60 + 5) * 1000))
    }
}
