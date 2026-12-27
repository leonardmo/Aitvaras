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

/// Whether a local model's agent runs outside the sandbox, which only the
/// user chooses and only in Full access.
struct SandboxChoice: Equatable {
    var outside: Bool
    /// It changes only between turns.
    var turnRuns: Bool

    init(outside: Bool, turnRuns: Bool = false) { (self.outside, self.turnRuns) = (outside, turnRuns) }

    /// `nil` where the chat has no such choice.
    init?(chat: ChatSummary) {
        guard chat.mayLeaveSandbox else { return nil }
        self.init(
            outside: chat.runsOutside,
            turnRuns: chat.state == .running || chat.state == .needsYou)
    }
}

private extension ChatSummary {
    /// Outside the sandbox now, or from the next turn if that differs. While
    /// a switch of agents waits, `sandboxNext` is still about the old one.
    var runsOutside: Bool { !(mayLeaveSandbox ? sandboxNext ?? sandboxed : sandboxed) }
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
    /// A chat on a local model: the picker says what can go wrong, and Full
    /// access keeps the sandbox (local-models.md).
    var local = false
    /// The choice to leave the sandbox, where the chat has it.
    var sandbox: SandboxChoice?
    /// In Full access outside the sandbox, also where the chat has no such
    /// choice: a turn another agent began there while a switch waits.
    var outside = false
    /// The highest mode a subchat can have now, and what its picker says
    /// beside the ones above; `nil` in any other chat.
    var limit: ChatMode?
    var limitReason = ""

    /// "The parent chat is in Ask".
    static func aboveParent(_ mode: ChatMode) -> String { "The parent chat is in \(mode.title)" }

    func allows(_ mode: ChatMode) -> Bool { limit.map { mode.rank <= $0.rank } ?? true }

    init(
        mode: ChatMode, open: Bool = false, endsMs: UInt64? = nil, turnStays: Bool? = nil, minutes: Int = 60,
        local: Bool = false, sandbox: SandboxChoice? = nil
    ) {
        (self.mode, self.open, self.endsMs, self.turnStays, self.minutes) = (mode, open, endsMs, turnStays, minutes)
        (self.local, self.sandbox, self.outside) = (local, sandbox, sandbox?.outside == true)
    }

    init(chat: ChatSummary, minutes: Int) {
        self.init(
            mode: chat.mode, open: chat.fullAccessOpen, endsMs: chat.fullAccessEndsMs,
            turnStays: chat.sandboxNext == nil ? nil : chat.sandboxed, minutes: minutes, local: chat.agent == .pi,
            sandbox: SandboxChoice(chat: chat))
        outside = chat.mode == .fullAccess && chat.runsOutside
        if let parent = chat.modeLimit { (limit, limitReason) = (parent, Self.aboveParent(parent)) }
    }

    /// What the dialog's button says: "For an Hour", "For 15 Minutes".
    var lengthTitle: String {
        length.replacingOccurrences(of: " hour", with: " Hour").replacingOccurrences(of: " minutes", with: " Minutes")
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
    /// Out of the sandbox, or back into it.
    var leaveSandbox: (Bool) -> Void = { _ in }
    /// The device that runs the chat, as in the middle of a sentence.
    var device = "this Mac"
    @State private var asking: LocalModelWarnings.Question?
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
                    ModePanel(
                        state: state, minutes: minutes, pick: pick, addHour: addHour, end: end,
                        ask: { asking = $0 }, enterSandbox: { leaveSandbox(false) }, close: close)
                }
                .help(help(minutes: minutes))
                if isOpen { endButton }
            }
        }
        .confirmationDialog(
            asking?.title ?? "", isPresented: Binding(get: { asking != nil }, set: { if !$0 { asking = nil } }),
            presenting: asking
        ) { question in
            switch question {
            case .fullAccess:
                Button(state.lengthTitle) { pick(.fullAccess(open: false)) }
                Button("Until I Turn It Off") { pick(.fullAccess(open: true)) }
            case .leaveSandbox:
                Button("Leave the Sandbox", role: .destructive) { leaveSandbox(true) }
            }
        } message: { question in
            Text(question.message(device: device))
        }
        // Another device can change the chat meanwhile: the question no
        // longer says what its buttons do then.
        .onChange(of: state.local) { asking = nil }
        .onChange(of: state.mode) { asking = nil }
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
    /// Opens a question instead of changing anything.
    var ask: (LocalModelWarnings.Question) -> Void = { _ in }
    var enterSandbox: () -> Void = {}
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

    var options: [PickerOption] {
        let modes = [ChatMode.ask, .auto, .fullAccess].map { choice in
            PickerOption(
                id: choice.title, symbol: choice.symbol, title: choice.title, detail: choice.explanation,
                note: !state.allows(choice) ? state.limitReason
                    : state.local ? LocalModelWarnings.line(choice, outside: state.outside) : nil,
                selected: choice == state.mode, risk: choice == .fullAccess, enabled: state.allows(choice)
            ) {
                if choice == state.mode {
                    close()
                } else if choice == .fullAccess, state.local {
                    close()
                    ask(.fullAccess)
                } else if choice == .fullAccess {
                    choosesLength = true
                } else {
                    pick(.mode(choice))
                    close()
                }
            }
        }
        if let sandbox = state.sandbox { return modes + [leaving(sandbox)] }
        guard showsLengths else { return modes }
        return modes + [
            length(state.length, symbol: "timer", open: false),
            length("Until I turn it off", symbol: "infinity", open: true),
        ]
    }

    /// Its own choice, with the stronger question; coming back has none.
    private func leaving(_ sandbox: SandboxChoice) -> PickerOption {
        let title = sandbox.outside ? "Back into the sandbox" : "Leave the sandbox…"
        let detail = sandbox.turnRuns ? "Once this turn has ended"
            : sandbox.outside ? "Runs in the sandbox again" : "Runs with your access to files and network"
        return PickerOption(
            id: title, symbol: sandbox.outside ? "shield" : "exclamationmark.shield", title: title, detail: detail,
            risk: !sandbox.outside, enabled: !sandbox.turnRuns
        ) {
            close()
            if sandbox.outside { enterSandbox() } else { ask(.leaveSandbox) }
        }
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
