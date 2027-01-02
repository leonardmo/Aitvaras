import AitvarasCore
import AitvarasTokens
import SwiftUI

/// How a project's box is laid out (shell-and-sidebar.md, "Projects as
/// boxes").
enum ProjectBox {
    /// Between the box's edge and its rows.
    static let inset = AitvarasTokens.Space.xs
    /// Its corners follow those of the rows inside.
    static let radius = AitvarasTokens.Radius.sm + inset
    /// Where the project's name starts, and below it its chats' glyphs.
    static let indent = AitvarasTokens.Space.sm + AitvarasTokens.Icon.frameMd + AitvarasTokens.Space.s
    /// A subchat's glyph starts where its parent's title does.
    static let subchatIndent = indent + AitvarasTokens.Icon.frameMd + AitvarasTokens.Space.sm
    /// A parent's chevron and the number of its subchats.
    static let foldWidth: CGFloat = 28
}

/// How many of a project's chats run or wait for the user, beside its name.
struct ActiveCount: View {
    let running: Int
    let waiting: Int

    var words: String {
        [waiting > 0 ? "\(waiting) waiting" : nil, running > 0 ? "\(running) running" : nil]
            .compactMap { $0 }.joined(separator: ", ")
    }

    var body: some View {
        if waiting + running > 0 {
            Text("\(waiting + running)")
                .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold))
                .monospacedDigit()
                .foregroundStyle(waiting > 0 ? AitvarasTokens.Palette.Neutral.ink : AitvarasTokens.Color.Text.secondary)
                .padding(.horizontal, AitvarasTokens.Space.xs)
                .frame(minWidth: AitvarasTokens.Icon.frameSm, minHeight: AitvarasTokens.Icon.frameSm)
                .background {
                    if waiting > 0 {
                        Capsule().fill(LinearGradient(
                            gradient: AitvarasTokens.Gradient.needsYou, startPoint: .topLeading,
                            endPoint: .bottomTrailing))
                    } else {
                        Capsule().fill(AitvarasTokens.Color.Fill.secondary)
                    }
                }
                .help(words)
                .accessibilityLabel(words)
        }
    }
}

/// The highlight of a sidebar row: selected, hovered or waiting.
struct SidebarRowStyle: ButtonStyle {
    var selected = false
    var needsYou = false
    var leading: CGFloat = AitvarasTokens.Space.sm
    /// Room for a second line.
    var tall = false
    /// Space at the trailing edge for buttons that lie over the row.
    var trailing: CGFloat = AitvarasTokens.Space.sm

    func makeBody(configuration: Configuration) -> some View {
        Face(style: self, configuration: configuration)
    }

    private struct Face: View {
        let style: SidebarRowStyle
        let configuration: Configuration
        @State private var hovering = false
        @Environment(\.nestedRadius) private var radius

        private var height: CGFloat {
            AitvarasTokens.Layout.rowHeight + (style.tall ? AitvarasTokens.Space.lg : 0)
        }

        var body: some View {
            configuration.label
                .lineLimit(1)
                .padding(.leading, style.leading)
                .padding(.trailing, style.trailing)
                .frame(maxWidth: .infinity, minHeight: height, maxHeight: height, alignment: .leading)
                .background {
                    if style.needsYou { NeedsYouBackground() }
                    if style.selected {
                        AitvarasTokens.Color.Surface.selection
                    } else if hovering {
                        AitvarasTokens.Color.Fill.hover
                    }
                }
                .clipShape(.rect(cornerRadius: radius, style: .continuous))
                .contentShape(.rect)
                .onHover { hovering = $0 }
        }
    }
}

/// What a chat's row shows besides its title and state.
struct RowMarks: Equatable {
    /// The device that runs it, when it's not this Mac.
    var device: String?
    /// A read-only copy of that device's chat.
    var copy = false
    /// That device can't be reached.
    var offline = false
    /// Why, in the tooltip.
    var why = "offline"
    /// That device is online but doesn't let this Mac in (D35).
    var notAllowed = false
    /// Something written here waits to be sent.
    var draft = false
    /// A command the user started there still runs.
    var command: String?

    init(
        device: String? = nil, copy: Bool = false, reach: DeviceReach = .current, link: DeviceLink = .offline,
        newer: Bool = false, draft: Bool = false, command: String? = nil
    ) {
        if link == .connecting { why = "connecting" }
        if link == .updateNeeded { why = newer ? "but this Mac needs an update" : "which needs an update" }
        self.command = command
        self.device = device
        self.copy = copy
        self.draft = draft
        offline = reach == .offline
        notAllowed = reach == .notAllowed
    }

    /// A chat of the device with `row`; without one it is gone, so offline.
    init(device: String, copy: Bool = false, reach: DeviceReach, row: DeviceRow?, draft: Bool, command: String? = nil) {
        self.init(
            device: device, copy: copy, reach: reach, link: row?.link ?? .offline, newer: row?.newer == true, draft: draft, command: command)
    }

    /// The row isn't what its device shows now.
    var away: Bool { offline || notAllowed }

    /// The row's tooltip: where the chat is.
    func help(title: String) -> String {
        guard let device else { return title }
        let place = copy ? "Copy from \(device)" : "On \(device)"
        return offline ? "\(place), \(why)" : notAllowed ? place + ", which doesn't allow this Mac" : place
    }
}

/// Opens the terminal of the command that runs. It lies over the row: a
/// button inside the row's own button never gets a click.
struct CommandMark: View {
    static let symbol = "terminal"
    static let width = AitvarasTokens.Icon.frameSm + AitvarasTokens.Space.xs

    let command: String
    let open: () -> Void

    static func help(_ command: String) -> String { "Command running: \(command)" }

    var body: some View {
        Button(action: open) {
            Image(systemName: Self.symbol)
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .frame(width: Self.width, height: AitvarasTokens.Layout.rowHeight, alignment: .trailing)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .help(Self.help(command))
        .accessibilityLabel(Self.help(command))
    }
}

struct ChatRowLabel: View {
    let placed: PlacedChat
    let marks: RowMarks
    let now: Date
    /// What a folded parent shows for its subchats, instead of its own.
    var status: ProjectStatus?
    /// The sidebar's row has a `CommandMark` over it instead.
    var showsCommand = true

    private var chat: ChatSummary { placed.chat }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            GlyphIcon(
                AitvarasGlyph(rawValue: chat.glyph) ?? .fallback, state: status.map { DotState($0.kind) } ?? chat.dot,
                label: status?.text)
            Text(chat.title)
                .truncationMode(.tail)
                .contentTransition(.opacity)
                .animation(
                    .timingCurve(AitvarasTokens.Easing.standard, duration: AitvarasTokens.Duration.standard),
                    value: chat.title)
            Spacer(minLength: 0)
            Group {
                if showsCommand, let command = marks.command {
                    mark(CommandMark.symbol, CommandMark.help(command))
                }
                if marks.draft {
                    mark("pencil.line", "Has an unsent draft")
                }
                if chat.mode == .fullAccess, !marks.copy {
                    mark("exclamationmark.shield", fullAccess)
                        .foregroundStyle(AitvarasTokens.Color.Risk.text)
                }
                if chat.restricted {
                    mark("lock", "Only local models may read it")
                }
                if chat.state == .moving {
                    mark("arrow.left.arrow.right", "Moving to another device")
                }
                if let device = marks.device {
                    mark(
                        marks.copy ? "doc.on.doc" : "server.rack",
                        marks.copy ? "A copy from \(device)" : "Runs on \(device)")
                }
                if chat.keepAwake {
                    mark("cup.and.saucer", "Keeps this Mac awake until the chat continues")
                }
                if let age {
                    Text(age)
                        .font(.system(size: AitvarasTokens.Text.caption))
                        .monospacedDigit()
                }
            }
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
        .opacity(marks.away ? 0.5 : 1)
    }

    private var fullAccess: String {
        guard !chat.fullAccessOpen, let ends = chat.fullAccessEndsMs else { return "Full access, no time limit" }
        let date = Date(timeIntervalSince1970: Double(ends) / 1000)
        return "Full access until \(date.formatted(date: .omitted, time: .shortened))"
    }

    private func mark(_ symbol: String, _ help: String) -> some View {
        Image(systemName: symbol)
            .font(.system(size: AitvarasTokens.Text.footnote))
            .help(help)
            .accessibilityLabel(help)
    }

    /// Only a chat that went quiet says how long ago: "2d".
    private var age: String? {
        guard chat.state == .seen else { return nil }
        let days = Int(now.timeIntervalSince1970 - Double(chat.updatedMs) / 1000) / 86_400
        guard days >= 1 else { return nil }
        return days < 7 ? "\(days)d" : days < 365 ? "\(days / 7)w" : "\(days / 365)y"
    }
}

/// Turns a row into a text field: Return keeps the text, Escape drops it.
struct InlineName: View {
    let prompt: String
    /// A click elsewhere is Escape.
    let dropsOnBlur: Bool
    let commit: (String) -> Void
    let cancel: () -> Void
    /// The name when the field opened. The agent may give another one
    /// meanwhile: Return on the old name changes nothing.
    @State private var opened: String
    @State private var text: String
    @FocusState private var focused: Bool
    @Environment(\.nestedRadius) private var radius

    init(
        _ prompt: String, text: String = "", dropsOnBlur: Bool = false, commit: @escaping (String) -> Void,
        cancel: @escaping () -> Void
    ) {
        self.prompt = prompt
        self.dropsOnBlur = dropsOnBlur
        self.commit = commit
        self.cancel = cancel
        _opened = State(initialValue: text)
        _text = State(initialValue: text)
    }

    var body: some View {
        TextField(prompt, text: $text)
            .textFieldStyle(.plain)
            .padding(.horizontal, AitvarasTokens.Space.sm)
            .frame(height: AitvarasTokens.Layout.rowHeight)
            .background(
                AitvarasTokens.Color.Surface.content,
                in: .rect(cornerRadius: radius, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(AitvarasTokens.Color.Line.focus)
            }
            .background { if dropsOnBlur { ClickElsewhere(action: cancel) } }
            .focused($focused)
            .onAppear { focused = true }
            .onChange(of: focused) { was, now in
                if dropsOnBlur, was, !now { cancel() }
            }
            .onSubmit {
                let name = text.trimmingCharacters(in: .whitespacesAndNewlines)
                if name.isEmpty || name == opened { cancel() } else { commit(name) }
            }
            .onExitCommand(perform: cancel)
    }
}

/// Calls `action` on a click outside its bounds. A text field keeps the
/// focus when the click lands on something that doesn't take it.
struct ClickElsewhere: NSViewRepresentable {
    /// Tests hold a button that no mouse holds.
    @MainActor static var buttonIsDown = { NSEvent.pressedMouseButtons != 0 }

    let action: () -> Void

    func makeNSView(context: Context) -> Watcher { Watcher() }
    func updateNSView(_ view: Watcher, context: Context) { view.action = action }
    static func dismantleNSView(_ view: Watcher, coordinator: ()) { view.stop() }

    final class Watcher: NSView {
        var action: () -> Void = {}
        private var monitor: Any?
        private var elsewhere = false

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            stop()
            guard window != nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(
                matching: [.leftMouseDown, .rightMouseDown, .leftMouseUp, .rightMouseUp]) { [weak self] event in
                self?.saw(event)
                return event
            }
        }

        /// The click arrives first: closing the field moves what is beside it
        /// away from the pointer.
        private func saw(_ event: NSEvent) {
            let down = event.type == .leftMouseDown || event.type == .rightMouseDown
            if down {
                elsewhere = event.window === window && !bounds.contains(convert(event.locationInWindow, from: nil))
            }
            guard elsewhere else { return }
            RunLoop.main.perform(inModes: [.default]) { [weak self] in
                MainActor.assumeIsolated {
                    // A window drag or an AppKit control keeps the release to
                    // itself, and gets here only once it is over.
                    guard let self, self.elsewhere, !down || !ClickElsewhere.buttonIsDown() else { return }
                    self.elsewhere = false
                    self.action()
                }
            }
        }

        func stop() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
        }
    }
}

/// How many wait, on an icon's corner.
struct CountBadge: View {
    let count: Int

    var body: some View {
        if count > 0 {
            Text("\(count)")
                .font(.system(size: 10, weight: AitvarasTokens.FontWeight.semibold))
                .monospacedDigit()
                .foregroundStyle(AitvarasTokens.Palette.Neutral.ink)
                .padding(.horizontal, 3)
                .frame(minWidth: 14, minHeight: 14, maxHeight: 14)
                .background(
                    LinearGradient(
                        gradient: AitvarasTokens.Gradient.needsYou, startPoint: .topLeading, endPoint: .bottomTrailing),
                    in: .capsule)
        }
    }
}
