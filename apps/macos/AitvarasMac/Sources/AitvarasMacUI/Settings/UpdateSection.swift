import AitvarasTokens
import AitvarasUpdates
import SwiftUI

/// This Mac's version and its Update button (D32, #148). The card asks
/// before anything installs; the two update settings follow in "Updates".
struct UpdateSection: View {
    let updates: UpdatesModel

    var body: some View {
        SettingsGroup(title: "Version") {
            SettingsRow(label: "\(UpdatesModel.appName) \(updates.running)", hint: status) {
                control
            }
            if let card = updates.card {
                SettingsRow(label: card.summary, bold: "Always Allow") {
                    HStack {
                        Button("Cancel") { updates.answer(approved: false) }
                        Button("Update") { updates.answer(approved: true) }
                            .keyboardShortcut(.defaultAction)
                    }
                    .disabled(updates.answering)
                }
            }
            if let feedback = updates.feedback {
                SettingsRow(label: feedback) { EmptyView() }
            }
        }
    }

    private var status: String {
        switch updates.state {
        case .unsupported(let reason): reason
        case .pinned: "Kept at this version. Turn off \"Keep this version\" to update."
        case .idle: ""
        case .checking: "Checking…"
        case .upToDate: "Up to date."
        case .available(let version): "Version \(version) is available."
        case .installing(let version): "Installing \(version). The app quits and opens again."
        case .downloading(let version): "Downloading \(version)…"
        case .ready(let version): "Version \(version) installs when you quit."
        case .failed(let message): "The update didn't install: \(message)"
        }
    }

    @ViewBuilder private var control: some View {
        switch updates.state {
        case .available(let version), .ready(let version):
            Button("Update to \(version)…") { updates.requestUpdate() }
                .disabled(updates.asking)
        case .idle, .upToDate, .failed:
            Button("Check for Updates") { updates.check() }
        case .checking, .installing, .downloading:
            ProgressView().controlSize(.small)
        case .unsupported, .pinned:
            EmptyView()
        }
    }
}
