import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The Devices page (devices-and-sync.md): paired devices and how they're
/// reached, pairing by link, and each device's own page with its agent CLIs
/// and sign-ins (agents.md, "Signing in from another device").
struct DevicesPane: View {
    let session: AppSession
    @State private var link = ""
    @State private var pairing = false
    @State private var unpairing: PairedDevice?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
                Text("Devices")
                    .font(.system(size: AitvarasTokens.Text.title3, weight: .semibold))
                if let problem = session.devicesProblem {
                    Label(problem, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(AitvarasTokens.Color.State.failed)
                }
                pairBox
                ForEach(session.devices) { device in
                    DeviceSection(session: session, device: device) { unpairing = device }
                }
            }
            .frame(maxWidth: AitvarasTokens.Chat.size * AitvarasTokens.ChatRatio.columnWidth, alignment: .leading)
            .padding(AitvarasTokens.Space.lg)
            .frame(maxWidth: .infinity)
        }
        .background(AitvarasTokens.Color.Surface.content)
        .confirmationDialog(
            "Unpair \(unpairing?.name ?? "")?",
            isPresented: Binding(get: { unpairing != nil }, set: { if !$0 { unpairing = nil } }),
            presenting: unpairing
        ) { device in
            Button("Unpair", role: .destructive) { session.unpair(device) }
        } message: { device in
            Text("This is final: \(device.name) is removed from all your devices and can't be paired again. Its chats stay on it, and the copies you have stay readable.")
        }
    }

    private var pairBox: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text("Pair a device")
                .font(.system(size: AitvarasTokens.Text.headline, weight: .semibold))
            Text("On the server, run `aitvarasd pair` and paste the link it prints. A link works once, for ten minutes.")
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            HStack(spacing: AitvarasTokens.Space.sm) {
                TextField("Pairing link", text: $link)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(pair)
                Button("Pair", action: pair)
                    .disabled(pairing || link.trimmingCharacters(in: .whitespaces).isEmpty
                        || session.deviceId == nil)
            }
        }
        .padding(AitvarasTokens.Space.lg)
        .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg))
    }

    private func pair() {
        guard !pairing else { return }
        pairing = true
        Task {
            _ = await session.pair(link: link)
            // The link is a one-time secret: it leaves the field either way.
            link = ""
            pairing = false
        }
    }
}

/// One paired device: its status and, while it's online, its page.
private struct DeviceSection: View {
    let session: AppSession
    let device: PairedDevice
    let unpair: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: "server.rack")
                Text(device.name)
                    .font(.system(size: AitvarasTokens.Text.headline, weight: .semibold))
                LinkBadge(link: device.row.link)
                Spacer()
                if let version = device.row.appVersion {
                    Text(version)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                Menu {
                    Button("Unpair…", role: .destructive, action: unpair)
                } label: {
                    Image(systemName: "ellipsis")
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
            }
            if device.isOnline, let details = device.details {
                UpdateLine(update: details.update)
                ForEach(details.clis, id: \.cli) { cli in
                    CliLine(
                        cli: cli,
                        tool: details.tools.first { $0.name == cli.title },
                        busy: details.logins.contains { $0.cli == cli.cli && !$0.stage.ended }
                    ) { session.signIn(cli.cli, on: device) }
                }
                ForEach(details.logins, id: \.id) { login in
                    LoginCard(session: session, device: device, login: login)
                }
            }
            // Other waiting cards from this device (a folder or a tool).
            let cards = device.approvals.rows.filter { card in
                !device.loginCards.values.contains(card.id)
            }
            ForEach(cards, id: \.id) { card in
                ApprovalCardBox(card: PlacedCard(place: .device(device.id), card: card, deviceName: device.name), session: session)
            }
        }
        .padding(AitvarasTokens.Space.lg)
        .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg))
    }
}

private struct LinkBadge: View {
    let link: DeviceLink

    var body: some View {
        let (text, color): (String, Color) = switch link {
        case .online: ("Online", AitvarasTokens.Color.State.finished)
        case .offline: ("Offline", AitvarasTokens.Color.Text.tertiary)
        case .connecting: ("Connecting…", AitvarasTokens.Color.Text.secondary)
        case .updateNeeded: ("Needs an update", AitvarasTokens.Color.State.needsYou)
        }
        Text(text)
            .font(.system(size: AitvarasTokens.Text.footnote, weight: .medium))
            .foregroundStyle(color)
    }
}

private struct UpdateLine: View {
    let update: DeviceUpdate

    var body: some View {
        switch update {
        case .upToDate:
            EmptyView()
        case .available(let version):
            Label("Version \(version) is available.", systemImage: "arrow.down.circle")
        case .availableManual(let version, let command):
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                Label("Version \(version) is available. Update it with:", systemImage: "arrow.down.circle")
                Text(command)
                    .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                    .textSelection(.enabled)
            }
        case .unsupported(let reason):
            Text(reason)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
    }
}

/// An agent CLI on the device and whether it's signed in.
private struct CliLine: View {
    let cli: CliRow
    let tool: ToolRow?
    /// A sign-in is already in progress.
    let busy: Bool
    let signIn: () -> Void

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Text(cli.title)
            Spacer()
            switch cli.state {
            case .signedIn:
                Label("Signed in", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(AitvarasTokens.Color.State.finished)
            case .missing:
                if let install = tool?.install {
                    Text(install)
                        .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                        .textSelection(.enabled)
                        .help("Not installed. Run this on the device.")
                } else {
                    Text("Not installed")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            case .apiKey:
                Label("API key", systemImage: "key")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .help("Signed in with an API key. Aitvaras uses it only if you added it (D13); Sign In replaces it with your subscription login.")
                Button("Sign In", action: signIn)
                    .disabled(busy)
            case .signedOut, .unknown:
                Button("Sign In", action: signIn)
                    .disabled(busy)
                    .help("Starts \(cli.title)'s own sign-in on the device; you approve it first")
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
    }
}

/// A sign-in in progress on the device: its approval card first, then the
/// link (with its host in large type, so a wrong site stands out) and the
/// code. Nothing opens without a tap (D13).
private struct LoginCard: View {
    let session: AppSession
    let device: PairedDevice
    let login: LoginRow
    @State private var code = ""
    @State private var showCode = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            HStack {
                Text("Signing in \(login.title)")
                    .font(.system(size: AitvarasTokens.Text.body, weight: .semibold))
                Spacer()
                if !login.stage.ended {
                    Button("Cancel") { session.cancelSignIn(login, on: device) }
                        .buttonStyle(.plain)
                        .foregroundStyle(AitvarasTokens.Color.Text.link)
                }
            }
            switch login.stage {
            case .approval:
                if let card = device.card(forLogin: login.id) {
                    ApprovalCardBox(
                        card: PlacedCard(place: .device(device.id), card: card, deviceName: device.name),
                        session: session)
                } else {
                    Text("Waiting for approval on \(device.name).")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            case .starting:
                HStack(spacing: AitvarasTokens.Space.sm) {
                    ProgressView().controlSize(.small)
                    Text("Starting \(login.title) on \(device.name)…")
                }
            case .waiting:
                waiting
            case .signedIn:
                Label("Signed in", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(AitvarasTokens.Color.State.finished)
            case .failed, .expired, .cancelled:
                Text(login.message ?? Self.ended(login.stage))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
        }
        .padding(AitvarasTokens.Space.md)
        .overlay(
            RoundedRectangle(cornerRadius: AitvarasTokens.Radius.sm)
                .stroke(AitvarasTokens.Color.Line.border))
    }

    private var layout: SignInCardLayout {
        SignInCardLayout(login: login, relayProblem: device.relays.problems[login.id])
    }

    @ViewBuilder
    private var waiting: some View {
        if let problem = layout.problem {
            Label(problem, systemImage: "exclamationmark.triangle.fill")
                .foregroundStyle(AitvarasTokens.Color.State.needsYou)
                .fixedSize(horizontal: false, vertical: true)
        }
        if let host = login.linkHost, login.link != nil {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                Text("Sign in at")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                Text(host)
                    .font(.system(size: AitvarasTokens.Text.title2, weight: .semibold, design: .monospaced))
                    .textSelection(.enabled)
            }
            if layout.offersBrowser {
                Button("Open in Browser") { Task { await session.openSignIn(login, on: device) } }
                    .buttonStyle(.borderedProminent)
                    .help(login.relaysCallback
                        ? "This Mac takes the browser's answer and passes it to \(device.name)"
                        : "Opens the sign-in page in your browser")
            }
        }
        if let deviceCode = login.deviceCode {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Text("Code")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                Text(deviceCode)
                    .font(.system(size: AitvarasTokens.Text.title2, weight: .semibold, design: .monospaced))
                    .textSelection(.enabled)
                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(deviceCode, forType: .string)
                } label: {
                    Image(systemName: "doc.on.doc")
                }
                .buttonStyle(.plain)
                .help("Copy the code")
            }
        }
        if login.acceptsCode {
            DisclosureGroup(
                "Use a code instead",
                isExpanded: Binding(get: { showCode || layout.codeOpen }, set: { showCode = $0 })
            ) {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                    if login.fallbackLink != nil {
                        Button("Open the page with the code") { session.openCodePage(login) }
                            .buttonStyle(.plain)
                            .foregroundStyle(AitvarasTokens.Color.Text.link)
                    }
                    HStack(spacing: AitvarasTokens.Space.sm) {
                        SecureField("Paste the code", text: $code)
                            .textFieldStyle(.roundedBorder)
                            .onSubmit(paste)
                        Button("Send", action: paste)
                            .disabled(code.isEmpty)
                    }
                }
            }
        }
        TimelineView(.periodic(from: .now, by: 30)) { context in
            let left = Int((Double(login.expiresMs) / 1000 - context.date.timeIntervalSince1970) / 60)
            Text(left > 0 ? "Expires in \(left) min" : "Expires soon")
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
        }
    }

    private func paste() {
        let sent = code
        // The code never stays on screen or in state.
        code = ""
        Task { _ = await session.pasteCode(sent, for: login, on: device) }
    }

    static func ended(_ stage: LoginStage) -> String {
        switch stage {
        case .expired: "The sign-in window closed. Start again."
        case .cancelled: "Cancelled."
        default: "The sign-in didn't work."
        }
    }
}

/// What a waiting sign-in card offers. When this Mac can't listen for the
/// browser's callback (the port is taken), the link would lead nowhere: the
/// card says why and opens the code route instead. Until the code route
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

extension LoginStage {
    var ended: Bool {
        switch self {
        case .signedIn, .failed, .expired, .cancelled: true
        case .approval, .starting, .waiting: false
        }
    }
}
