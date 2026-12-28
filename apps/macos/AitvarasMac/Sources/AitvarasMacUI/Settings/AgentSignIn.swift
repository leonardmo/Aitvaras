import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// An account on a device, as its sign-ins name it. An agent's first account
/// goes by the agent's own name or by none.
struct SignInSpot: Hashable {
    let place: Place
    let cli: SignInCli
    let account: String?

    init(place: Place, cli: SignInCli, account: String?) {
        self.place = place
        self.cli = cli
        self.account = account ?? cli.agent?.backend
    }

    func isSigned(by login: LoginRow) -> Bool {
        login.cli == cli && (login.account ?? cli.agent?.backend) == account
    }
}

/// What went wrong outside the CLI's own sign-in: the device didn't answer,
/// a code was refused.
struct SignInProblem: Equatable {
    let text: String
    /// The sign-in it is about; `nil` when none could start. It has nothing
    /// to say once that one ended.
    var login: String?
    /// The account's last sign-in when starting one failed. A newer one came
    /// through after all, and speaks for itself.
    var after: String?
}

/// What an account's row shows about signing in: the sign-in in progress, or
/// why the last one didn't work. How older ones went is nobody's business
/// (devices-and-sign-in.md, "Signing in an agent").
struct AccountSignIn: Equatable {
    var login: LoginRow?
    var problem: String?
    /// The problem is that the device couldn't tell whether it is signed in,
    /// or read its models: Try Again asks its CLI again and starts no sign-in.
    var checksAgain = false

    init(login: LoginRow? = nil, problem: String? = nil, checksAgain: Bool = false) {
        self.login = login
        self.problem = problem
        self.checksAgain = checksAgain
    }

    /// `unchecked`: why the device couldn't tell its state. `unlisted`: why
    /// it couldn't read the account's models.
    init(
        _ spot: SignInSpot, state: SignInState, unchecked: String? = nil, unlisted: String? = nil, logins: [LoginRow],
        problem: SignInProblem?
    ) {
        let own = logins.filter(spot.isSigned(by:))
        if let open = own.last(where: { !$0.stage.ended }) {
            self.init(login: open, problem: problem?.login == open.id ? problem?.text : nil)
        } else if state == .signedIn {
            self.init(problem: unlisted, checksAgain: unlisted != nil)
        } else if let unchecked {
            self.init(problem: unchecked, checksAgain: true)
        } else {
            let couldntStart = problem.flatMap { problem in
                problem.login == nil && (own.isEmpty || own.last?.id == problem.after) ? problem.text : nil
            }
            self.init(problem: couldntStart ?? own.last.flatMap(Self.failure))
        }
    }

    /// Cancelled and finished ones have nothing left to say.
    private static func failure(_ login: LoginRow) -> String? {
        switch login.stage {
        case .failed: login.message ?? "The sign-in didn't work."
        case .expired: login.message ?? "The sign-in took too long. Start it again."
        case .signedIn, .cancelled, .approval, .starting, .waiting: nil
        }
    }
}

/// What an account's row can do about signing in.
struct SignInActions {
    var start: () -> Void = {}
    var checkAgain: () -> Void = {}
    var cancel: (LoginRow) -> Void = { _ in }
    var openBrowser: (LoginRow) -> Void = { _ in }
    var openCodePage: (LoginRow) -> Void = { _ in }
    var paste: (LoginRow, String) async -> Void = { _, _ in }
}

/// One account, and everything about signing it in: the row grows with the
/// site, the code and what went wrong, and is a plain row again after.
struct AccountRow<Options: View, Approval: View>: View {
    let title: String
    var hint = ""
    let state: SignInState
    let signIn: AccountSignIn
    /// Asked for, and not in the list yet.
    var starting = false
    /// The device it signs in on.
    let device: String
    /// Why this Mac can't take the browser's answer.
    var relayProblem: String?
    /// The time to count from; the clock's when `nil`.
    var now: Date?
    let actions: SignInActions
    /// `approval` is the card itself, not only a line that it waits.
    var approvable = false
    @ViewBuilder let options: Options
    /// The card that asks for the sign-in, where it can be answered here.
    @ViewBuilder let approval: Approval

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsRow(label: title, hint: hint) {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    status
                    options
                }
            }
            if signIn.login != nil || signIn.problem != nil {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
                    if let problem = signIn.problem { ProblemLine(text: problem) }
                    if let login = signIn.login {
                        SignInSteps(
                            login: login, device: device, relayProblem: relayProblem, now: now, actions: actions,
                            approvable: approvable
                        ) { approval }
                        .id(login.id)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, AitvarasTokens.Space.lg)
                .padding(.top, AitvarasTokens.Space.xs)
                .padding(.bottom, AitvarasTokens.Space.lg)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }

    @ViewBuilder private var status: some View {
        if signIn.login != nil || starting {
            Text("Signing in…")
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        } else {
            switch state {
            case .signedIn:
                Label("Signed in", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(AitvarasTokens.Color.State.finished)
                if signIn.checksAgain {
                    Button("Try Again", action: actions.checkAgain)
                        .buttonStyle(.aitvaras(.secondary, size: .sm))
                }
            case .missing:
                Text("Not installed")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            case .unknown where signIn.checksAgain:
                Button("Try Again", action: actions.checkAgain)
                    .buttonStyle(.aitvaras(.secondary, size: .sm))
            case .unknown:
                // Not checked yet: never shown as signed out (P3).
                Text("Checking…")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            case .apiKey, .signedOut:
                Button(signIn.problem == nil ? "Sign In…" : "Try Again", action: actions.start)
                    .buttonStyle(.aitvaras(.secondary, size: .sm))
            }
        }
    }
}

private struct ProblemLine: View {
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(AitvarasTokens.Color.State.failed)
                .accessibilityHidden(true)
            Text(text)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
        }
        .font(.aitvaras(.body))
    }
}

/// A sign-in in progress: its approval card first, then the site (its host
/// in large type, so a wrong one stands out) and the code. Nothing opens
/// without a click (D13).
struct SignInSteps<Approval: View>: View {
    let login: LoginRow
    let device: String
    let relayProblem: String?
    let now: Date?
    let actions: SignInActions
    let approvable: Bool
    @ViewBuilder let approval: Approval
    /// The user asked for the code route.
    @State private var wantsCode = false
    @State private var code = ""
    @State private var sending = false

    private var layout: SignInCardLayout { SignInCardLayout(login: login, relayProblem: relayProblem) }
    private var usesCode: Bool { login.acceptsCode && (wantsCode || layout.codeOpen) }

    var body: some View {
        switch login.stage {
        case .approval:
            approval
            // The card's Deny does the same.
            if !approvable { foot {} buttons: { cancel } }
        case .starting:
            HStack(spacing: AitvarasTokens.Space.sm) {
                ProgressView().controlSize(.small)
                Text("Starting \(login.title) on \(device)…")
            }
            foot {} buttons: { cancel }
        case .waiting:
            waiting
        case .signedIn, .failed, .expired, .cancelled:
            EmptyView()
        }
    }

    @ViewBuilder private var waiting: some View {
        if let problem = layout.problem { ProblemLine(text: problem) }
        if let host = login.site(forCode: usesCode) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                Text(host)
                    .font(.system(size: AitvarasTokens.Text.title2, weight: .semibold))
                    .textSelection(.enabled)
                TimelineView(.periodic(from: .now, by: 30)) { context in
                    Text("\(advice) \(expiry(now ?? context.date))")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        if let deviceCode = login.deviceCode { codeWell(deviceCode) }
        if usesCode {
            SecureField("Code from the website", text: $code)
                .textFieldStyle(.roundedBorder)
                .onSubmit(paste)
                .disabled(sending)
        }
        foot {
            if usesCode, layout.offersBrowser {
                Button("Use the Browser Instead") { wantsCode = false }
            } else if login.acceptsCode, !usesCode {
                Button("Use a Code Instead") { wantsCode = true }
            }
        } buttons: {
            cancel
            if usesCode {
                if login.fallbackLink != nil {
                    Button("Open Page") { actions.openCodePage(login) }
                        .buttonStyle(.aitvaras(code.isEmpty ? .primary : .secondary))
                }
                Button("Continue", action: paste)
                    .buttonStyle(.aitvaras(code.isEmpty ? .secondary : .primary))
                    .disabled(code.isEmpty || sending)
            } else if layout.offersBrowser, login.link != nil {
                Button("Open in Browser") { actions.openBrowser(login) }
                    .buttonStyle(.aitvaras(.primary))
                    .help(login.relaysCallback
                        ? "This Mac takes the browser's answer and passes it to \(device)"
                        : "Opens the sign-in page in your browser")
            }
        }
    }

    private var advice: String {
        if usesCode { return "Open the page, sign in, and paste the code it shows." }
        return login.deviceCode == nil ? "Sign in there, then come back." : "Sign in there and enter this code."
    }

    private func expiry(_ now: Date) -> String {
        let left = Int((Double(login.expiresMs) / 1000 - now.timeIntervalSince1970) / 60)
        return left > 1 ? "This expires in \(left) minutes." : "This expires soon."
    }

    private func codeWell(_ deviceCode: String) -> some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Text(deviceCode)
                .font(.system(size: AitvarasTokens.Text.title2, weight: .semibold, design: .monospaced))
                .textSelection(.enabled)
            Spacer(minLength: 0)
            Button("Copy") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(deviceCode, forType: .string)
            }
            .buttonStyle(.aitvaras(.secondary, size: .sm))
            .accessibilityLabel("Copy the code")
        }
        .padding(AitvarasTokens.Space.md)
        .background(
            AitvarasTokens.Color.Surface.cardWell,
            in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
    }

    private var cancel: some View {
        Button("Cancel") { actions.cancel(login) }
            .buttonStyle(.aitvaras(.secondary))
    }

    /// The other way in sits alone on the left, as on a card.
    private func foot(
        @ViewBuilder _ other: () -> some View, @ViewBuilder buttons: () -> some View
    ) -> some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            other()
                .buttonStyle(.aitvaras(.plain))
                .padding(.leading, -AitvarasTokens.Control.paddingMd)
            Spacer(minLength: 0)
            buttons()
        }
    }

    private func paste() {
        guard !code.isEmpty, !sending else { return }
        let sent = code
        // The code never stays on screen or in state.
        code = ""
        sending = true
        Task {
            await actions.paste(login, sent)
            sending = false
        }
    }
}

/// What a waiting sign-in offers. When this Mac can't listen for the
/// browser's callback (the port is taken), the link would lead nowhere: the
/// row says why and opens the code route instead. Until the code route
/// exists, the browser button stays as a retry rather than a dead end.
struct SignInCardLayout: Equatable {
    let problem: String?
    let offersBrowser: Bool
    let codeOpen: Bool

    init(login: LoginRow, relayProblem: String?) {
        let failed = login.relaysCallback && relayProblem != nil
        let blocked = failed && login.acceptsCode
        problem = failed ? relayProblem : nil
        offersBrowser = !blocked
        codeOpen = blocked
    }
}

extension LoginRow {
    /// Where the button leads: the page for the code can be another site.
    func site(forCode: Bool) -> String? {
        if forCode, let page = fallbackLink { return URL(string: page)?.host() }
        return link == nil ? nil : linkHost
    }
}

extension LoginStage {
    var ended: Bool {
        switch self {
        case .signedIn, .failed, .expired, .cancelled: true
        case .approval, .starting, .waiting: false
        }
    }
}
