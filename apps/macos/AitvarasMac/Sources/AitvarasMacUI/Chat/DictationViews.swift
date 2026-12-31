import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The mic before Send (composer.md, "Dictation").
struct MicButton: View {
    let recording: Bool
    let press: () -> Void

    private var label: String { recording ? "Stop and insert text" : "Dictate" }

    var body: some View {
        Button(action: press) {
            Image(systemName: "mic").font(.system(size: AitvarasTokens.Text.body))
        }
        .buttonStyle(.aitvaras(recording ? .secondary : .plain, size: .sm, shape: .icon))
        .keyboardShortcut("d", modifiers: [.command, .shift])
        .help("\(label) (⇧⌘D)")
        .accessibilityLabel(label)
    }
}

/// The editor's place while the user speaks or it becomes text.
struct DictationStrip: View {
    /// False once the recording has ended.
    let records: Bool
    /// `nil` while macOS asks for the microphone.
    var since: Date?
    var levels: [Float] = []
    let discard: () -> Void
    /// Esc first puts away what lies over the chat. False: nothing did.
    var escape: () -> Bool = { false }
    /// Return, as in the editor.
    var send: () -> Void = {}

    /// Return or Esc for another field, such as Find in Chat, isn't for the
    /// recording.
    private func unlessTypedElsewhere(_ action: () -> Void) {
        let typed = NSApp.currentEvent?.type == .keyDown && NSApp.keyWindow?.firstResponder is NSTextView
        if !typed { action() }
    }

    /// What was said is gone for good, so Esc never means both.
    func discard(by event: NSEvent?) {
        if event?.type == .keyDown, event?.keyCode == 53, escape() { return }
        discard()
    }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Button { unlessTypedElsewhere { discard(by: NSApp.currentEvent) } } label: {
                Image(systemName: "xmark").font(.system(size: AitvarasTokens.Text.body))
            }
            .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
            .keyboardShortcut(records ? KeyboardShortcut.cancelAction : nil)
            .help("Discard recording")
            .accessibilityLabel("Discard recording")
            if records {
                SoundWave(levels: levels)
                TimelineView(.periodic(from: since ?? .now, by: 1)) { time in
                    Text(verbatim: TurnPanelModel.minutes(since.map(time.date.timeIntervalSince) ?? 0))
                        .font(.aitvaras(.footnote))
                        .monospacedDigit()
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                .accessibilityLabel("Recording")
            } else {
                Text("Transcribing…")
                    .font(.system(size: Appearance.shared.chatSize))
                    .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                Spacer(minLength: 0)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background {
            if records {
                Button("Send") { unlessTypedElsewhere(send) }
                    .keyboardShortcut(.defaultAction)
                    .hidden()
                    .accessibilityHidden(true)
            }
        }
    }
}

/// How loud it was, the latest at the right.
struct SoundWave: View {
    let levels: [Float]
    @Environment(\.accessibilityReduceMotion) private var still

    static let bar: CGFloat = 2
    static let step: CGFloat = 4
    /// With Reduce Motion the row stands and one bar in so many changes.
    static let calm = 5

    var body: some View {
        Canvas { context, size in
            let count = max(0, Int(size.width / Self.step))
            for (index, level) in Self.shown(levels, bars: count, still: still).enumerated() {
                let height = max(Self.bar, CGFloat(level) * size.height)
                let bar = CGRect(
                    x: CGFloat(index) * Self.step, y: (size.height - height) / 2, width: Self.bar, height: height)
                context.fill(
                    Path(roundedRect: bar, cornerRadius: Self.bar / 2), with: .color(AitvarasTokens.Color.Text.secondary))
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: AitvarasTokens.Control.heightSm)
        .accessibilityHidden(true)
    }

    /// One level per bar, left to right.
    static func shown(_ levels: [Float], bars: Int, still: Bool) -> [Float] {
        guard bars > 0 else { return [] }
        if still {
            let now = levels.last ?? 0
            return (0..<bars).map { $0 % calm == 0 ? now : 0 }
        }
        let last = levels.suffix(bars)
        return Array(repeating: 0, count: bars - last.count) + last
    }
}

/// The quiet lines above the editor.
struct DictationLines: View {
    let dictation: Dictation
    let place: DraftPlace

    var body: some View {
        if let model = dictation.view?.model, let line = DictationWords.download(model) {
            DictationLine(text: line) {
                if case .downloading = model.state {
                    DictationLineButton("Pause", action: dictation.pauseDownload)
                } else {
                    DictationLineButton("Resume", action: dictation.download)
                }
            }
        }
        if let note = dictation.note, note.place == place {
            DictationLine(text: note.text) {
                if note.kind == .microphoneSettings {
                    DictationLineButton("Open Settings") { MicrophoneSettings.open() }
                }
            }
        }
        if let failed = dictation.failed(in: place) {
            DictationLine(text: DictationWords.failure(failed.problem, seconds: failed.seconds)) {
                if failed.problem == .noModel {
                    if DictationWords.canDownload(dictation.view?.model) {
                        DictationLineButton("Download", action: dictation.download)
                    } else if dictation.view?.model?.state == .ready {
                        DictationLineButton("Try Again") { dictation.retry(failed.id) }
                    }
                } else {
                    DictationLineButton("Try Again") { dictation.retry(failed.id) }
                }
                DictationLineButton("Delete") { dictation.discard(failed.id) }
            }
        }
    }
}

private struct DictationLine<Buttons: View>: View {
    let text: String
    @ViewBuilder let buttons: Buttons

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
            Text(verbatim: text)
                .font(.aitvaras(.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
            buttons
        }
    }
}

private struct DictationLineButton: View {
    let title: String
    let action: () -> Void

    init(_ title: String, action: @escaping () -> Void) { (self.title, self.action) = (title, action) }

    var body: some View {
        Button(title, action: action)
            .buttonStyle(.plain)
            .font(.aitvaras(.footnote, weight: .medium))
            .foregroundStyle(AitvarasTokens.Color.Text.link)
    }
}

@MainActor
enum MicrophoneSettings {
    static func open() {
        guard let page = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
        else { return }
        NSWorkspace.shared.open(page)
    }
}

/// What dictation says, the same on every device (composer.md).
enum DictationWords {
    static let question = "Download the speech model?"

    static func explanation(_ model: SpeechModel) -> String {
        "Dictation needs a speech model of \(size(model.size)) on this device. It is downloaded once. "
            + "The recording never leaves this device.\n\n"
            + "\(model.name) by NVIDIA, licensed under CC BY 4.0, converted by ggml-org."
    }

    static func size(_ bytes: UInt64) -> String { "\(megabytes(bytes)) MB" }

    private static func megabytes(_ bytes: UInt64) -> UInt64 { (bytes + 500_000) / 1_000_000 }

    /// While it is on its way; `nil` before and after.
    static func download(_ model: SpeechModel) -> String? {
        switch model.state {
        case .ready, .missing: nil
        case .downloading(let done): "Speech model: \(megabytes(done)) of \(size(model.size))"
        case .paused(let done, let why):
            "Speech model: \(megabytes(done)) of \(size(model.size)). \(why ?? "Paused.")"
        }
    }

    static func canDownload(_ model: SpeechModel?) -> Bool {
        if case .missing = model?.state { true } else { false }
    }

    @MainActor static func failure(_ problem: DictationProblem, seconds: UInt64) -> String {
        let what = switch problem {
        case .interrupted: "The recording was interrupted"
        case .closed: "Aitvaras closed before this recording was text"
        case .failed, .slow: "This recording couldn't be turned into text"
        case .noModel: "The speech model is missing or damaged"
        }
        return "\(what) (\(TurnPanelModel.minutes(TimeInterval(seconds))))."
    }
}
