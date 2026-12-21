import AitvarasCore
import AitvarasTokens
import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

/// What a waiting device's card says (devices-and-sync.md, "Adding a
/// device"). Names come from other devices: shown as plain text, shortened
/// by the core.
struct JoinCardContent: Equatable {
    let symbol: String
    let title: String
    let subtitle: String
    let code: String
    let note: String
    /// The user can say yes on this Mac.
    let asks: Bool

    init(_ device: WaitingDevice) {
        let name = device.name.isEmpty ? "a device without a name" : "“\(device.name)”"
        symbol = device.hasScreen ? "laptopcomputer.and.iphone" : "server.rack"
        let kind = device.hasScreen ? "A device with a screen" : "A server"
        subtitle = device.introducedBy.isEmpty ? kind : "\(kind), paired on \(device.introducedBy)"
        code = device.code
        asks = device.canApprove
        if device.canApprove {
            title = "Let \(name) join your devices?"
            note = "Only if you just added it, and it shows this code."
        } else {
            title = "\(name.prefix(1).uppercased())\(name.dropFirst()) waits for your OK"
            let on = Self.list(device.approveOn)
            note = "Say yes on \(on ?? "another of your devices with a screen"). It shows the same code there."
        }
    }

    /// "Mac", "Mac or Phone", "Mac, Phone or Tablet".
    static func list(_ names: [String]) -> String? {
        guard let last = names.last else { return nil }
        let rest = names.dropLast()
        return rest.isEmpty ? last : "\(rest.joined(separator: ", ")) or \(last)"
    }
}

/// What this Mac says about itself while it isn't one of the user's devices.
struct OwnStateContent: Equatable {
    let title: String
    let text: String
    let code: String?
    /// It can stop waiting, here only.
    let stops: Bool

    init?(_ state: GroupState) {
        switch state {
        case .alone, .member:
            return nil
        case .waiting(let on, let code):
            title = "Waiting for your OK on \(JoinCardContent.list(on) ?? "another of your devices")"
            text = "Say yes there if it shows this code. Nothing syncs with this Mac before."
            self.code = code
            stops = true
        case .removed(let by):
            title = by.map { "This Mac was removed on \($0)" } ?? "This Mac was removed"
            text = "It no longer syncs with your other devices. What's on it stays. To bring it back, pair it again."
            code = nil
            stops = false
        }
    }
}

/// The code both devices show, large and easy to compare.
struct CodeWell: View {
    let code: String

    var body: some View {
        Text(verbatim: code)
            .font(.system(size: AitvarasTokens.Text.title2, weight: .semibold, design: .monospaced))
            .foregroundStyle(AitvarasTokens.Color.Text.primary)
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.vertical, AitvarasTokens.Space.sm)
            .frame(maxWidth: .infinity)
            .background(
                AitvarasTokens.Color.Surface.cardWell,
                in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
            .accessibilityLabel("Code \(code.map(String.init).joined(separator: " "))")
    }
}

/// A device that waits: the card with its code, and Allow where the user can
/// say yes.
struct JoinCard: View {
    let session: AppSession
    let device: WaitingDevice
    @State private var inputs = CardInputs()

    var body: some View {
        JoinCardView(
            device: device, inputs: inputs,
            turnDown: { answer { await session.turnDown(device) } },
            letIn: { answer { await session.letIn(device) } })
    }

    /// The buttons work again when nothing came of it (the user closed
    /// Touch ID).
    private func answer(_ action: @escaping @MainActor () async -> Void) {
        Task {
            await action()
            inputs = CardInputs()
        }
    }
}

struct JoinCardView: View {
    let device: WaitingDevice
    let inputs: CardInputs
    let turnDown: @MainActor @Sendable () -> Void
    let letIn: @MainActor @Sendable () -> Void

    var body: some View {
        let content = JoinCardContent(device)
        let no = RowButton(title: content.asks ? "Don't Allow" : "Remove", kind: .normal, action: turnDown)
        AskCard(
            content: CardContent(
                symbol: content.symbol, title: content.title, subtitle: content.subtitle,
                tone: content.asks ? .needsYou : .quiet, body: .code(content.code, note: content.note),
                buttons: content.asks ? [no, RowButton(title: "Allow…", kind: .primary, action: letIn)] : [no]),
            inputs: inputs)
    }
}

/// This Mac waits, or was removed.
struct OwnStateBox: View {
    let state: GroupState
    /// Stops waiting; none in the gallery.
    var stopWaiting: (() async -> Void)?
    @State private var asking = false
    @State private var stopping = false

    var body: some View {
        if let content = OwnStateContent(state) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                Text(content.title)
                    .font(.system(size: AitvarasTokens.Text.headline, weight: .semibold))
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                Text(content.text)
                    .font(.system(size: AitvarasTokens.Text.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                if let code = content.code { CodeWell(code: code) }
                if content.stops, stopWaiting != nil {
                    Button("Stop Waiting…") { asking = true }
                        .buttonStyle(.aitvaras(.secondary))
                        .disabled(stopping)
                }
            }
            .confirmationDialog("Stop waiting for your OK?", isPresented: $asking) {
                Button("Stop Waiting", role: .destructive) {
                    stopping = true
                    Task {
                        await stopWaiting?()
                        stopping = false
                    }
                }
            } message: {
                Text("This Mac forgets the devices it paired with. Your other devices aren't told, and still show it waiting until you turn it down there. To join later, pair again.")
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(AitvarasTokens.Space.lg)
            .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg))
        }
    }
}

/// Settings > Add device: paste another device's link, or show one from
/// this Mac.
struct AddDevicePage: View {
    let session: AppSession

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle("Add device")
            if let problem = session.devicesProblem {
                HStack(alignment: .firstTextBaseline) {
                    Label(problem, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(AitvarasTokens.Color.State.failed)
                    if session.canRetryDeviceKey {
                        Spacer()
                        Button("Try Again") { Task { await session.continueWithDeviceKey() } }
                    }
                }
            }
            OwnStateBox(state: session.group.state, stopWaiting: session.stopWaiting)
            SettingsGroup(title: "Pair a device or server") { PasteLink(session: session) }
            SettingsGroup(title: "Or show a link on this Mac") { ShowLink(session: session) }
        }
    }
}

private struct PasteLink: View {
    let session: AppSession
    @State private var link = ""
    @State private var pairing = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text("Paste the link the other device shows. On a server, `aitvarasd pair` prints one.")
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            HStack(spacing: AitvarasTokens.Space.sm) {
                TextField("Pairing link", text: $link)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(pair)
                Button("Pair…", action: pair)
                    .buttonStyle(.aitvaras(.primary))
                    .disabled(pairing || link.trimmingCharacters(in: .whitespaces).isEmpty
                        || session.deviceId == nil)
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
        .padding(AitvarasTokens.Space.lg)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func pair() {
        guard !pairing else { return }
        pairing = true
        Task {
            // The link is a one-time secret: it leaves the field, unless
            // the user closed the question and may want to try again.
            if await session.pair(link: link) != .cancelled { link = "" }
            pairing = false
        }
    }
}

private struct ShowLink: View {
    let session: AppSession
    @State private var asking = false

    var body: some View {
        Group {
            if let offer = session.pairingOffer {
                OfferView(offer: offer) { session.hidePairingLink() }
            } else {
                HStack(spacing: AitvarasTokens.Space.lg) {
                    Text("Shows a code to scan and a link to copy. They work once, for 10 minutes.")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button("Show Link…") {
                        asking = true
                        Task {
                            await session.showPairingLink()
                            asking = false
                        }
                    }
                    .buttonStyle(.aitvaras(.secondary))
                    .disabled(asking || session.deviceId == nil)
                }
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
        .padding(AitvarasTokens.Space.lg)
    }
}

/// The link as a code to scan and to copy, with the time left.
private struct OfferView: View {
    let offer: PairingOffer
    let stop: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: AitvarasTokens.Space.lg) {
            if let code = PairingCode.image(offer.link) {
                Image(nsImage: code)
                    .interpolation(.none)
                    .resizable()
                    .frame(width: 168, height: 168)
                    .padding(AitvarasTokens.Space.sm)
                    // A code needs a light margin to scan, also in the dark.
                    .background(.white, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
                    .accessibilityLabel("Pairing code")
            }
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                Text("Scan the code with the new device, or copy the link. It works once.")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Button("Copy Link") { PairingCode.copy(offer.link) }
                        .buttonStyle(.aitvaras(.secondary))
                    Button("Stop", action: stop)
                        .buttonStyle(.aitvaras(.plain))
                }
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    Text(PairingCode.left(until: offer.expiresMs, now: context.date))
                        .monospacedDigit()
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                }
                .font(.system(size: AitvarasTokens.Text.footnote))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

enum PairingCode {
    static func image(_ link: String) -> NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(link.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let image = NSImage(size: output.extent.size)
        image.addRepresentation(NSCIImageRep(ciImage: output))
        return image
    }

    /// Copies the link marked as a secret, so clipboard histories skip it.
    static func copy(_ link: String, to pasteboard: NSPasteboard = .general) {
        pasteboard.clearContents()
        pasteboard.setString(link, forType: .string)
        pasteboard.setString("", forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
    }

    /// "9:42 left".
    static func left(until expiresMs: UInt64, now: Date) -> String {
        let seconds = max(0, Int((Double(expiresMs) / 1000 - now.timeIntervalSince1970).rounded(.up)))
        return "\(seconds / 60):\(String(format: "%02d", seconds % 60)) left"
    }
}

/// Before macOS asks for the login password for the device key, or after
/// reading it failed (D32: a self-signed build asks once after each update).
struct DeviceKeyDialog: View {
    let notice: DeviceKeyNotice
    let proceed: () -> Void
    let later: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            switch notice {
            case .macOSWillAsk:
                Text("macOS will ask for your login password").font(.headline)
                Text("""
                    Aitvaras needs this Mac's device key from your Keychain. Until Aitvaras is signed with \
                    a Developer ID, macOS asks once after each update before the new version may use it.
                    """)
                Text("""
                    Enter your login password and choose Always Allow: with Allow, macOS asks again each \
                    time Aitvaras opens. Aitvaras never sees the password.
                    """)
            case .failed(let message):
                Text("Your other devices are unreachable").font(.headline)
                Text(message)
                Text("Aitvaras didn't replace anything in your Keychain. Everything on this Mac keeps working.")
            }
            HStack {
                Spacer()
                Button("Later", action: later)
                    .keyboardShortcut(.cancelAction)
                Button(notice == .macOSWillAsk ? "Continue" : "Try Again", action: proceed)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(AitvarasTokens.Space.xl)
        .frame(width: 420)
        .interactiveDismissDisabled()
    }
}
