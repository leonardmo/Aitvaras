import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the user picked in the Mode picker.
enum ModeChoice: Equatable {
    case mode(ChatMode)
    /// Full access for its usual time, or until the user turns it off.
    case fullAccess(open: Bool)

    var mode: ChatMode {
        switch self {
        case .mode(let mode): mode
        case .fullAccess: .fullAccess
        }
    }

    var isOpen: Bool { self == .fullAccess(open: true) }
}

/// The mode a chat is in, as the Mode chip and its picker show it.
struct ModeState: Equatable {
    var mode: ChatMode = .auto
    /// Full access without a time limit.
    var open = false
    var endsMs: UInt64?
    /// Where the running turn's process is, if the next one's will differ:
    /// the sandbox can't follow it.
    var turnStays: Bool?
    /// How long Full access lasts, by the setting on the chat's device.
    var minutes = 60

    init(mode: ChatMode, open: Bool = false, endsMs: UInt64? = nil, turnStays: Bool? = nil, minutes: Int = 60) {
        (self.mode, self.open, self.endsMs, self.turnStays, self.minutes) = (mode, open, endsMs, turnStays, minutes)
    }

    init(chat: ChatSummary, minutes: Int) {
        self.init(
            mode: chat.mode, open: chat.fullAccessOpen, endsMs: chat.fullAccessEndsMs,
            turnStays: chat.sandboxNext == nil ? nil : chat.sandboxed, minutes: minutes)
    }

    func minutesLeft(at date: Date) -> Int? {
        guard mode == .fullAccess, !open else { return nil }
        return endsMs.map { FullAccessClock(endsMs: $0).minutes(at: date) }
    }

    /// "For an hour", "For 15 minutes".
    var length: String {
        switch minutes {
        case 60: "For an hour"
        case let some where some % 60 == 0: "For \(some / 60) hours"
        default: "For \(minutes) minutes"
        }
    }

    /// What the running turn does otherwise than the mode says.
    var turnNote: String? {
        switch turnStays {
        case true?: "This turn stays in the sandbox. The next one runs outside it."
        case false?: "This turn still runs outside the sandbox, so it asks about everything."
        case nil: nil
        }
    }
}

/// The Mode chip (composer.md). Without a time limit it says so and ends
/// Full access with one click.
struct ModeChip: View {
    let state: ModeState
    let pick: (ModeChoice) -> Void
    /// Only in a chat that exists: a new one has no clock yet.
    var addHour: (() -> Void)?
    let end: () -> Void
    @Environment(\.chipInPill) private var inPill

    var body: some View {
        TimelineView(.everyMinute) { time in
            let minutes = state.minutesLeft(at: time.date)
            HStack(spacing: AitvarasTokens.Space.xxs) {
                ChipPicker(chip: Chip(
                    text: isOpen ? "Full access, no time limit" : state.mode.title, symbol: state.mode.symbol,
                    tone: state.mode == .fullAccess ? .risk : .neutral, opensMenu: true,
                    detail: minutes.map { "\($0) min" },
                    detailColor: minutes.map {
                        $0 <= 5 ? AitvarasTokens.Color.State.needsYou : AitvarasTokens.Color.Risk.text
                    })
                ) { close in
                    ModePanel(state: state, minutes: minutes, pick: pick, addHour: addHour, end: end, close: close)
                }
                .help(help(minutes: minutes))
                if isOpen { endButton }
            }
        }
    }

    private var isOpen: Bool { state.mode == .fullAccess && state.open }

    private var endButton: some View {
        Button(action: end) {
            Image(systemName: "xmark")
                .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold))
                .foregroundStyle(AitvarasTokens.Color.Risk.text)
                .frame(width: AitvarasTokens.Control.heightMd, height: AitvarasTokens.Control.heightMd)
                .background(inPill ? .clear : AitvarasTokens.Color.Risk.fill, in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .help("End Full access")
        .accessibilityLabel("End Full access")
    }

    private func help(minutes: Int?) -> String {
        if isOpen { return "Full access until you turn it off" }
        if let minutes { return "Full access ends in \(minutes) min" }
        return state.mode.explanation
    }
}

/// The Mode picker's panel. Full access opens its two lengths first, so
/// nothing changes before one is chosen.
struct ModePanel: View {
    let state: ModeState
    let minutes: Int?
    let pick: (ModeChoice) -> Void
    var addHour: (() -> Void)?
    let end: () -> Void
    let close: () -> Void
    @State var choosesLength = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            PickerList(title: "Permissions", options: options, startsAt: showsLengths ? state.length : nil)
                // Return takes the usual time once the lengths are there.
                .id(showsLengths)
            if state.mode == .fullAccess { duration }
            if let note = state.turnNote {
                Text(note)
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .frame(width: PickerMetrics.width, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, AitvarasTokens.Space.s)
            }
        }
    }

    private var showsLengths: Bool { choosesLength && state.mode != .fullAccess }

    private var options: [PickerOption] {
        let modes = [ChatMode.ask, .auto, .fullAccess].map { choice in
            PickerOption(
                id: choice.title, symbol: choice.symbol, title: choice.title, detail: choice.explanation,
                selected: choice == state.mode, risk: choice == .fullAccess
            ) {
                if choice == state.mode {
                    close()
                } else if choice == .fullAccess {
                    choosesLength = true
                } else {
                    pick(.mode(choice))
                    close()
                }
            }
        }
        guard showsLengths else { return modes }
        return modes + [
            length(state.length, symbol: "timer", open: false),
            length("Until I turn it off", symbol: "infinity", open: true),
        ]
    }

    private func length(_ title: String, symbol: String, open: Bool) -> PickerOption {
        PickerOption(id: title, symbol: symbol, title: title, detail: "Full access in this chat", risk: true) {
            pick(.fullAccess(open: open))
            close()
        }
    }

    private var duration: some View {
        HStack(spacing: AitvarasTokens.Space.s) {
            Text(state.open ? "No time limit" : minutes.map { "Ends in \($0) min" } ?? state.length)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .monospacedDigit()
            Spacer(minLength: AitvarasTokens.Space.sm)
            if state.open {
                button("End Now", action: end)
            } else {
                if let addHour, minutes != nil { button("Add an Hour", action: addHour) }
                button("No Time Limit") { pick(.fullAccess(open: true)) }
            }
        }
        .font(.aitvaras(.footnote))
        .padding(.horizontal, AitvarasTokens.Space.s)
    }

    private func button(_ title: String, action: @escaping () -> Void) -> some View {
        Button(title, action: action).buttonStyle(.aitvaras(.secondary, size: .sm))
    }
}
