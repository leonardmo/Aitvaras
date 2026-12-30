import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The speech model on this Mac's page (settings-and-empty-states.md).
struct DictationGroup: View {
    let dictation: Dictation

    var body: some View {
        // A copy without the speech engine has none.
        if let model = dictation.view?.model {
            SpeechModelRow(
                model: model, download: dictation.download, pause: dictation.pauseDownload,
                remove: dictation.removeModel)
        }
    }
}

struct SpeechModelRow: View {
    let model: SpeechModel
    var download: () -> Void = {}
    var pause: () -> Void = {}
    var remove: () -> Void = {}
    @State private var showsLicenses = false

    var body: some View {
        SettingsGroup(title: "Dictation") {
            SettingsRow(label: model.name, hint: Self.hint(model)) {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    button("Licenses…") { showsLicenses = true }
                    switch model.state {
                    case .missing: button("Download", download)
                    case .downloading: button("Pause", pause)
                    case .paused: button("Resume", download)
                    case .ready: button("Remove", remove)
                    }
                }
            }
        }
        .sheet(isPresented: $showsLicenses) {
            LicensesSheet(title: "Licenses of dictation", text: dictationNotices())
        }
    }

    private func button(_ title: String, _ action: @escaping () -> Void) -> some View {
        Button(title, action: action).buttonStyle(.aitvaras(.secondary, size: .sm))
    }

    static func hint(_ model: SpeechModel) -> String {
        DictationWords.download(model)
            ?? "\(DictationWords.size(model.size)), by NVIDIA (CC BY 4.0). Speech becomes text on this device only."
    }
}
