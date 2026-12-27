import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// "May use this device" (D35, devices-and-sign-in.md): the user's other
/// devices, each Always or Never. The words are the core's.
struct AccessGroup: View {
    let session: AppSession
    let place: Place
    let rows: [AccessRow]
    /// After a change on this Mac, whose rows are read, not sent.
    var changed: () -> Void = {}
    @State private var asking = false

    var body: some View {
        if !rows.isEmpty {
            let host = place == .mac ? nil : session.name(of: place)
            AccessRows(
                title: "May use \(host ?? "this Mac")",
                lines: accessLines(rows: rows, me: session.deviceId ?? "", thisDevice: "Mac", host: host),
                ready: !asking, set: set, ask: ask)
        }
    }

    private func set(_ line: AccessLine, _ allowed: Bool) {
        guard allowed != line.allowed, let row = rows.first(where: { $0.device == line.device }) else { return }
        Task {
            await session.setAccess(row, allowed: allowed, on: place)
            changed()
        }
    }

    private func ask() {
        asking = true
        Task {
            await session.askAccess(to: place)
            asking = false
        }
    }
}

struct AccessRows: View {
    let title: String
    let lines: [AccessLine]
    var ready = true
    let set: (AccessLine, Bool) -> Void
    let ask: () -> Void

    var body: some View {
        SettingsGroup(title: title) {
            ForEach(lines, id: \.device) { line in
                SettingsRow(label: line.label, hint: line.hint) {
                    SegmentedControl(
                        label: "\(line.label) may use it", options: [(true, "Always"), (false, "Never")],
                        selection: Binding(get: { line.allowed }, set: { set(line, $0) }))
                        .fixedSize()
                        .disabled(!line.canChange)
                }
                if let ask = line.ask { AskForAccess(line: ask, ready: ready, press: self.ask) }
            }
        }
    }
}

/// Below this Mac's own row: where the user can say yes, why it isn't
/// here, and the button that asks.
private struct AskForAccess: View {
    let line: AccessAskLine
    let ready: Bool
    let press: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            HStack(spacing: AitvarasTokens.Space.lg) {
                Text(verbatim: line.text)
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let button = line.button {
                    Button(button, action: press)
                        .buttonStyle(.aitvaras(.primary))
                        .disabled(!ready)
                }
            }
            if let code = line.code { CodeWell(code: code) }
            if let command = line.command {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Text(verbatim: command)
                        .font(.system(size: AitvarasTokens.Text.footnote).monospaced())
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button("Copy") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(command, forType: .string)
                    }
                    .buttonStyle(.aitvaras(.secondary))
                }
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
        .padding(AitvarasTokens.Space.lg)
    }
}

extension AccessRequest {
    var location: SettingsLocation { .accessAsk(on: place.deviceId, by: row.device) }
}

/// A device that asks. The yes is the same as the switch's, with the user's
/// check; the core refuses it once the request ended.
struct AccessRequestCard: View {
    let session: AppSession
    let request: AccessRequest
    @State private var inputs = CardInputs()

    var body: some View {
        AccessAskCardView(
            card: accessAskCard(
                row: request.row, thisDevice: "Mac",
                host: request.place == .mac ? nil : session.name(of: request.place)),
            inputs: inputs, answer: answer)
    }

    /// The buttons work again when nothing came of it (the user closed
    /// Touch ID).
    private func answer(_ allowed: Bool) {
        Task {
            await session.answer(request, allowed: allowed)
            inputs = CardInputs()
        }
    }
}

struct AccessAskCardView: View {
    let card: AccessAskCard
    let inputs: CardInputs
    let answer: @MainActor @Sendable (Bool) -> Void

    var body: some View {
        AskCard(
            content: CardContent(
                symbol: "laptopcomputer.and.iphone", title: card.title, subtitle: card.subtitle,
                tone: .needsYou, body: .code(card.code, note: card.note),
                buttons: [
                    RowButton(title: "Don't Allow", kind: .normal) { answer(false) },
                    RowButton(title: "Allow…", kind: .primary) { answer(true) },
                ]),
            inputs: inputs)
    }
}
