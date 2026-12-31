import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the terminal panel's head and foot say (terminal-panel.md, "States").
@MainActor
struct TerminalHead: Equatable {
    enum Mark: Equatable {
        case dot(DotState)
        case symbol(String)
    }

    enum Foot: Equatable {
        case confirm
        /// Off while it is stopping already.
        case stop(enabled: Bool)
        case again
        case ended
    }

    var mark: Mark
    var title: String
    var risk = false
    var foot: Foot

    static func asks(risky: Bool) -> TerminalHead {
        TerminalHead(
            mark: .symbol(risky ? CommandWarnings.symbol : "terminal"), title: "Run this command?", risk: risky,
            foot: .confirm)
    }

    /// The device can't be reached; Stop is kept for it.
    static func away(_ device: String) -> TerminalHead {
        TerminalHead(
            mark: .symbol("wifi.slash"), title: "\(device) can't be reached. What runs there goes on.",
            foot: .stop(enabled: true))
    }

    static func waits(for device: String) -> TerminalHead {
        TerminalHead(mark: .symbol("wifi.slash"), title: "Stops as soon as \(device) answers", foot: .stop(enabled: false))
    }

    /// Nothing but Stop can be kept for a device that doesn't answer.
    var isAway: Bool { mark == .symbol("wifi.slash") }

    static func failed(_ reason: String) -> TerminalHead {
        TerminalHead(mark: .dot(.failed), title: reason, foot: .again)
    }

    init(mark: Mark, title: String, risk: Bool = false, foot: Foot) {
        self.mark = mark
        self.title = title
        self.risk = risk
        self.foot = foot
    }

    init(_ state: CommandState) {
        self = switch state {
        case .running: Self(mark: .dot(.running), title: "Running", foot: .stop(enabled: true))
        case .background:
            Self(mark: .dot(.running), title: "Still running in the background", foot: .stop(enabled: true))
        case .stopping: Self(mark: .dot(.running), title: "Stopping", foot: .stop(enabled: false))
        case .cantStop:
            Self(
                mark: .dot(.failed), title: "Couldn't be stopped. It may run with admin rights.",
                foot: .stop(enabled: true))
        case .ended(code: 0): Self(mark: .symbol("checkmark"), title: "Finished", foot: .ended)
        case .ended(let code?): Self(mark: .dot(.failed), title: "Ended with code \(code)", foot: .ended)
        case .ended: Self(mark: .dot(.failed), title: "Ended by a signal", foot: .ended)
        case .stoppedByUser: Self(mark: .dot(.stopped), title: "Stopped by you", foot: .ended)
        case .unreadable:
            Self(mark: .dot(.failed), title: "Stopped: its output couldn't be shown", foot: .ended)
        }
    }
}

/// A chat's terminal panel: what the user is asked before a command runs,
/// or the command with its output.
struct TerminalPanel: View {
    let commands: Commands
    let chat: String

    var body: some View {
        switch commands.panels[chat] {
        case .asks(let suggested, let warnings, let folder):
            CommandPanel(
                head: .asks(risky: !warnings.isEmpty), command: suggested.command, device: commands.device, folder: folder, warnings: warnings,
                close: close, run: { commands.confirm(in: chat) }) { EmptyView() }
        case .failed(let suggested, let reason):
            CommandPanel(
                head: .failed(reason), command: suggested.command, device: commands.device, close: close,
                again: { commands.runAgain(in: chat) }) { EmptyView() }
        case .run(let id):
            // The row may come a moment after the start.
            if let row = commands.row(id) {
                RunPanel(commands: commands, row: row, close: close).id(id)
            } else {
                Color.clear
            }
        case nil: EmptyView()
        }
    }

    private func close() { commands.close(chat) }
}

private struct RunPanel: View {
    let commands: Commands
    let row: CommandRow
    let close: () -> Void
    @State private var output: TerminalOutput?
    @State private var paste: Paste?

    private struct Paste { let text: String, lines: Int }

    var body: some View {
        CommandPanel(
            head: commands.head(row), command: row.command, device: commands.device, folder: row.folder,
            time: .init(started: row.startedMs, ended: row.endedMs), others: commands.rows(of: row.chat),
            shown: row.id, sent: output?.sent == true, close: close,
            stop: { commands.stop(row) },
            again: { commands.runAgain(in: row.chat) },
            send: { if let output { commands.send(row, sent: output.sending()) } },
            pick: { commands.open($0) }
        ) {
            if let output {
                TerminalView(
                    output: output, label: "Output of \(row.command)", takesKeys: row.running && commands.reachable,
                    takesFocus: { commands.takeFocus(row.id) },
                    send: { commands.type($0, into: row.id) },
                    resized: { commands.resize(row.id, columns: $0, rows: $1) },
                    askPaste: { paste = Paste(text: $0, lines: $1) })
            }
        }
        .confirmationDialog(
            "Paste \(paste?.lines ?? 0) lines?", isPresented: Binding(get: { paste != nil }, set: { if !$0 { paste = nil } }),
            presenting: paste
        ) { paste in
            Button("Paste") { commands.type(.paste(text: paste.text), into: row.id) }
        } message: { _ in
            Text("The command gets each line as if you pressed Return after it.")
        }
        .onAppear { if output == nil { output = commands.output(of: row.id) } }
        .onDisappear { [output] in Task { await output?.close() } }
        .onChange(of: row.running) { _, running in
            if !running { AccessibilityNotification.Announcement(TerminalHead(row.state).title).post() }
        }
    }
}

/// The panel's look, apart from where its content comes from, so the
/// gallery shows the same one.
struct CommandPanel<Output: View>: View {
    struct Time { let started: UInt64, ended: UInt64? }

    let head: TerminalHead
    let command: String
    /// The paired device it runs on; none on this Mac.
    var device: String?
    var folder: String?
    var warnings: [String] = []
    var time: Time?
    /// The chat's commands, to pick from when there are several.
    var others: [CommandRow] = []
    var shown: String?
    var sent = false
    var now: Date?
    let close: () -> Void
    var run: () -> Void = {}
    var stop: () -> Void = {}
    var again: () -> Void = {}
    var send: () -> Void = {}
    var pick: (CommandRow) -> Void = { _ in }
    @ViewBuilder let output: Output

    private var asks: Bool { head.foot == .confirm }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            title
            commandBlock
            Text(place)
                .font(.system(size: AitvarasTokens.Text.caption))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if !warnings.isEmpty {
                WarningStrip(warnings: warnings)
                    .clipShape(.rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
            }
            if head.foot == .confirm || head.foot == .again {
                Spacer(minLength: 0)
            } else {
                output
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(AitvarasTokens.Color.Surface.terminal)
                    .clipShape(.rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
            }
            foot
        }
        .padding(AitvarasTokens.Space.md)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(AitvarasTokens.Color.Surface.content)
        .overlay(alignment: .leading) {
            // Upright, as it is in a row.
            HStack(spacing: 0) { Divider() }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Terminal")
    }

    private var place: String {
        let folder = folder.map { ", in the folder \($0)" } ?? ""
        guard let device else { return "On this Mac\(folder). As you, outside the sandbox." }
        return "On \(device)\(folder). With your rights there, outside the sandbox."
    }

    private var title: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            switch head.mark {
            case .dot(let state): StateDot(state: state).accessibilityHidden(true)
            case .symbol(let name): Image(systemName: name).accessibilityHidden(true)
            }
            if others.count > 1 {
                Menu {
                    ForEach(others, id: \.id) { other in
                        Button { pick(other) } label: {
                            Text(verbatim: "\(Self.oneLine(other.command)): \(TerminalHead(other.state).title)")
                        }
                        .disabled(other.id == shown)
                    }
                } label: { headline }
                .menuStyle(.button)
                .buttonStyle(.plain)
                .fixedSize(horizontal: false, vertical: true)
                .help("The commands of this chat")
            } else {
                headline
            }
            if let time { clock(time) }
            Spacer(minLength: 0)
            Button(action: close) { Image(systemName: "xmark") }
                .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
                .help("Close. What runs goes on.")
                .accessibilityLabel("Close the terminal")
        }
        .font(.system(size: AitvarasTokens.Text.footnote))
        .foregroundStyle(head.risk ? AitvarasTokens.Color.Risk.text : AitvarasTokens.Color.Text.primary)
    }

    private var headline: some View {
        Text(verbatim: head.title)
            .fontWeight(AitvarasTokens.FontWeight.semibold)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.isHeader)
    }

    @ViewBuilder private func clock(_ time: Time) -> some View {
        let text = { (date: Date) in
            let end = time.ended.map { Double($0) / 1000 } ?? date.timeIntervalSince1970
            return Text(verbatim: TurnPanelModel.minutes(end - Double(time.started) / 1000))
        }
        Group {
            if let now {
                text(now)
            } else {
                TimelineView(.periodic(from: .now, by: 1)) { text($0.date) }
            }
        }
        .monospacedDigit()
        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
    }

    /// The whole command. While it runs, more than eight lines scroll.
    private var commandBlock: some View {
        let lines = Text("\(Text(verbatim: "$ ").foregroundStyle(AitvarasTokens.Palette.Dusk.light))\(Text(verbatim: command).foregroundStyle(AitvarasTokens.Color.Text.terminalCommand))")
            .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(AitvarasTokens.Space.md)
        return ViewThatFits(in: .vertical) {
            Self.onGround(lines)
            Self.onGround(ScrollView { lines })
        }
        .frame(
            maxHeight: asks ? .infinity : 8 * TerminalStyles.cell.height + 2 * AitvarasTokens.Space.md, alignment: .top)
        .fixedSize(horizontal: false, vertical: !asks && Self.isShort(command))
        .layoutPriority(asks ? 1 : 0)
    }

    private static func onGround(_ view: some View) -> some View {
        view.background(AitvarasTokens.Color.Surface.terminal)
            .clipShape(.rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
    }

    static func isShort(_ command: String) -> Bool { command.count < 200 && command.count { $0.isNewline } < 7 }

    static func oneLine(_ command: String) -> String {
        let line = command.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
        return line.count > 40 || line.count < command.count ? line.prefix(40) + "…" : line
    }

    @ViewBuilder private var foot: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Spacer(minLength: 0)
            switch head.foot {
            case .confirm:
                Button("Cancel", action: close).buttonStyle(.aitvaras(.secondary))
                // Never the default button, and never focused: a Return
                // meant for the message starts nothing.
                Button("Run", action: run)
                    .buttonStyle(.aitvaras(.primary))
                    .focusable(false)
            case .stop(let enabled):
                if !head.isAway { sendButton(.plain) }
                Button("Stop", action: stop).buttonStyle(.aitvaras(.secondary)).disabled(!enabled)
            case .again:
                againButton
            case .ended:
                againButton
                sendButton(.primary)
            }
        }
    }

    private var againButton: some View {
        Button("Run Again", action: again).buttonStyle(.aitvaras(.secondary)).focusable(false)
    }

    private func sendButton(_ kind: AitvarasButtonStyle.Kind) -> some View {
        Button(sent ? "Sent" : "Send to Chat", action: send)
            .buttonStyle(.aitvaras(kind))
            .disabled(sent)
            .help("The agent only sees the output when you send it.")
    }
}

/// What makes a command risky, on a strip of its own.
struct WarningStrip: View {
    let warnings: [String]

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Image(systemName: CommandWarnings.symbol).accessibilityHidden(true)
            Text(warnings.joined(separator: ", "))
                .fixedSize(horizontal: false, vertical: true)
        }
        .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.medium))
        .foregroundStyle(AitvarasTokens.Color.Risk.text)
        .padding(.horizontal, AitvarasTokens.Space.md)
        .padding(.vertical, AitvarasTokens.Space.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(AitvarasTokens.Color.Risk.fill)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Careful: \(warnings.joined(separator: ", "))")
    }
}

/// The chat with its terminal at the right: beside it, or over it where
/// both don't fit.
struct WithTerminal<Content: View>: View {
    /// Those of the device the open chat runs on.
    let commands: Commands?
    let chat: String?
    var appearance: Appearance = .shared
    @ViewBuilder let content: Content
    @State private var width: CGFloat = 0
    @State private var dragStart: CGFloat?

    private var shown: Bool { chat.map { commands?.panels[$0] != nil } ?? false }

    /// How wide the panel is, and whether it lies over the chat.
    static func place(width: CGFloat, wanted: CGFloat) -> (panel: CGFloat, over: Bool) {
        let panel = min(wanted, max(AitvarasTokens.Layout.sidebarWidthMin, width - AitvarasTokens.Space.s2xl))
        return (panel, width - panel < AitvarasTokens.Layout.contentMinWidth)
    }

    var body: some View {
        let place = Self.place(width: width, wanted: appearance.terminalWidth)
        ZStack(alignment: .trailing) {
            content.padding(.trailing, shown && !place.over ? place.panel : 0)
            if shown, let commands, let chat {
                TerminalPanel(commands: commands, chat: chat)
                    .id(chat)
                    .frame(width: place.panel)
                    .overlay(alignment: .leading) { handle(place.panel) }
                    .tokenShadow(AitvarasTokens.Shadow.floating, visible: place.over)
                    .transition(Motion.allowsMovement ? .move(edge: .trailing) : .identity)
            }
        }
        .clipped()
        .animation(Motion.allowsMovement ? AitvarasTokens.Spring.snappy : nil, value: shown)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private func handle(_ panel: CGFloat) -> some View {
        Color.clear
            .frame(width: AitvarasTokens.Space.sm)
            .contentShape(.rect)
            .pointerStyle(.columnResize)
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { drag in
                        let from = dragStart ?? panel
                        dragStart = from
                        appearance.setTerminalWidth(from - drag.translation.width)
                    }
                    .onEnded { _ in dragStart = nil })
            .accessibilityHidden(true)
    }
}
