import AitvarasCore
import Foundation

/// What an approval card says, read from a tool's name and input. Everything
/// in the input shows somewhere on the card: the user decides about all of it.
struct RequestContent: Equatable {
    var symbol = "wrench.adjustable"
    var title: String
    /// One secondary line: what it is about, such as the file.
    var reason: String?
    /// Why the agent wants to run a command, in its own words. A claim: the
    /// card marks it as one (D19).
    var said: String?
    /// The whole command, in its terminal.
    var command: String?
    /// The rest of the input, in mono.
    var detail: String?
    /// What goes out in the user's name: each text whole, and where it
    /// belongs, such as a line of a file.
    var texts: [Sent] = []
    /// The card about the user's servers, for its answers.
    var server: ServerAskView?
    var warnings: [String] = []
    /// Dangerous even without a warning.
    var alwaysRisky = false
    /// Why the Auto reviewer stopped this call (D33).
    var stopped: String?
    /// Why the Auto reviewer couldn't judge this call at all, such as one
    /// too long for it: a note, not a risk.
    var unreviewed: String?

    /// What the button that remembers the answer says. For a command with
    /// hosts of its own it opens the hosts, and later commands still ask.
    var always = "Always allow in this project"
    /// The one command it would store instead, exactly as it is stored
    /// (#543). The card shows it whole.
    var alwaysCommand: String?

    struct Sent: Equatable {
        let label: String
        let text: String
    }

    /// What the list can't promise; Settings says it too.
    static let listNote =
        "It can still do anything the sandbox allows: the agent can change the files it runs."

    /// The longest command a button names itself.
    static let longestOnButton = 32

    /// How much of a command and of a reason shows before Show all.
    static let mostLines = 3
    static let mostOfCommand = 200
    static let mostOfReason = 160

    /// The start of a longer text; nil when it shows whole.
    static func cut(_ text: String, most: Int) -> String? {
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
        let start = lines.prefix(mostLines).joined(separator: "\n").unicodeScalars.prefix(most)
        guard start.count < text.unicodeScalars.count else { return nil }
        var shown = String(String.UnicodeScalarView(start))
        while shown.last?.isWhitespace == true { shown.removeLast() }
        return shown + "…"
    }

    /// The command and the reason as the card shows them.
    func shown(all: Bool) -> (command: String?, said: String?) {
        guard !all else { return (command, said) }
        return (
            command.map { Self.cut($0, most: Self.mostOfCommand) ?? $0 },
            said.map { Self.cut($0, most: Self.mostOfReason) ?? $0 })
    }

    /// What the button that shows the rest says; nil when nothing is cut.
    var more: String? {
        let cut = shown(all: false)
        guard cut.command != command || cut.said != said else { return nil }
        let lines = command.map { $0.split(separator: "\n", omittingEmptySubsequences: false).count } ?? 0
        return lines > Self.mostLines ? "Show all \(lines) lines" : "Show all"
    }

    var risky: Bool { alwaysRisky || !warnings.isEmpty || stopped != nil }

    /// The same request, stopped by the reviewer for `reason`, or not
    /// judged by it because of `unreviewed`.
    func stopped(_ reason: String?, unreviewed: String? = nil) -> RequestContent {
        var content = self
        content.stopped = reason.map(Self.visible).flatMap { $0.isEmpty ? nil : $0 }
        content.unreviewed = unreviewed.map(Self.visible).flatMap { $0.isEmpty ? nil : $0 }
        return content
    }

    /// The answer holds for the whole chat: whether it may use sensitive
    /// memories although it has web access.
    func forChat(_ whole: Bool) -> RequestContent {
        var content = self
        if whole { content.symbol = "lock" }
        return content
    }

    /// A comment, a review or a push, in the core's words instead of the
    /// input's.
    func publishing(_ publish: PublishView?, title: String) -> RequestContent {
        guard let publish else { return self }
        var content = self
        content.symbol = publish.pushes ? "arrow.up" : "text.bubble"
        content.title = Self.visible(title)
        content.reason = Self.visible(publish.place)
        content.detail = nil
        content.texts = publish.texts.map { Sent(label: Self.visible($0.label), text: Self.visible($0.text)) }
        return content
    }

    /// One of the user's servers, or one command there (D42), in the core's
    /// words instead of the input's.
    func onServer(_ server: ServerAskView?, title: String) -> RequestContent {
        guard let server else { return self }
        var content = self
        let warns = server.confirm?.warns == true
        content.symbol = warns ? "exclamationmark.triangle" : "server.rack"
        content.alwaysRisky = warns
        content.server = server
        content.title = Self.visible(title)
        content.reason = server.place.isEmpty ? nil : Self.visible(server.place)
        content.said = nil
        content.command = server.command.map(Self.visible)
        content.detail = nil
        content.texts = server.lines.map { Sent(label: Self.visible($0.label), text: Self.visible($0.text)) }
        if let reason = server.reason {
            content.texts.append(Sent(label: Self.serverReason, text: Self.visible(reason)))
        }
        if !server.keys.isEmpty {
            let label = warns ? "The key now" : server.asks.count > 1 ? "The servers' keys" : "The server's key"
            content.texts.append(
                Sent(label: label, text: server.keys.map(Self.visible).joined(separator: "\n")))
        }
        return content
    }

    /// Over the agent's reason on a server's card: nobody has checked it (D19).
    static let serverReason = "Why, in the agent's words, not checked"

    /// The same request, whose "Always allow" stores only `command`.
    func allowing(_ command: String?) -> RequestContent {
        guard let command else { return self }
        var content = self
        let shown = Self.visible(command)
        content.alwaysCommand = shown
        content.always = shown.count > Self.longestOnButton ? "Always allow this command" : "Always allow \(shown)"
        return content
    }

    /// `title` names the tool when nothing better is known; `detail` is its
    /// input as JSON, which can be cut off at the end. `hosts`: what this one
    /// command would reach, and `command`: that it is a shell command, as the
    /// core says.
    init(
        tool: String, title: String? = nil, summary: String, detail: String, warnings: [String], hosts: [String] = [],
        command isCommand: Bool = false
    ) {
        self.warnings = warnings
        let tool = Self.withoutAgent(tool)
        let name = Self.plainName(tool)
        // A connected tool always shows its own name.
        self.title = name == tool ? title ?? "Use \(name)" : "Use \(name)"
        let input = (try? JSONSerialization.jsonObject(with: Data(detail.utf8))) as? [String: Any]
        let outside = Self.outside.contains(tool)

        let withHosts = !hosts.isEmpty
        if withHosts { always = hosts.count > 1 ? "Always allow these hosts" : "Always allow this host" }

        let shell = Self.shells.contains(tool.lowercased())
        if outside || withHosts || shell || isCommand,
           var input, let line = Self.commandLine(input["command"] ?? input["cmd"]) {
            symbol = outside ? "exclamationmark.shield" : withHosts ? "globe" : "terminal"
            self.title = outside ? "Run a command outside the sandbox" : withHosts || !shell ? tool : "Run a command"
            alwaysRisky = outside
            command = Self.visible(line)
            input["command"] = nil
            // Both keys at once is odd: the second one stays in the detail.
            if line == Self.commandLine(input["cmd"]) { input["cmd"] = nil }
            for key in ["reason", "description"] {
                if said == nil, let text = input[key] as? String, let line = Self.oneLine(text) {
                    said = line
                    input[key] = nil
                }
            }
            if !input.isEmpty { self.detail = Self.visible(Self.lines(input)) }
            return
        }

        if outside {
            symbol = "exclamationmark.shield"
            self.title = "Run a command outside the sandbox"
            alwaysRisky = true
        } else if let input, tool.lowercased() == "webfetch", input["url"] is String {
            symbol = "globe"
            self.title = "Open a web page"
        } else if let input, input["file_path"] is String || input["path"] is String {
            switch tool.lowercased() {
            case "write": (symbol, self.title) = ("pencil", "Write a file")
            case "edit", "multiedit", "notebookedit": (symbol, self.title) = ("pencil", "Edit a file")
            case "read": (symbol, self.title) = ("doc.text", "Read a file")
            default: break
            }
        }
        if !summary.isEmpty, summary != tool { reason = Self.visible(summary) }
        if let input {
            if !input.isEmpty { self.detail = Self.visible(Self.lines(input)) }
        } else if !["", "null"].contains(detail) {
            self.detail = Self.visible(detail)
        }
        // Without its details, the summary is all there is.
        if let reason, self.detail == reason { self.detail = nil }
    }

    /// Tools whose `command` is a shell line.
    static let shells: Set = ["bash", "monitor", "shell", "commandexecution"]
    /// The tool that leaves the sandbox: by its name, as the agents call
    /// it, and by its title, which is all the Activity pane knows.
    static let outside: Set = [
        "run_outside_sandbox", "mcp__aitvaras__run_outside_sandbox", "Run a command outside the sandbox",
    ]

    /// The Activity pane's titles say who asks: "Bash (Claude Code)".
    private static func withoutAgent(_ title: String) -> String {
        for agent in [" (Claude Code)", " (Codex)"] where title.hasSuffix(agent) {
            return String(title.dropLast(agent.count))
        }
        return title
    }

    /// "mcp__calendar__add_event" is "add_event (calendar)".
    static func plainName(_ tool: String) -> String {
        let parts = tool.components(separatedBy: "__")
        guard parts.count >= 3, parts[0] == "mcp" else { return tool }
        return "\(parts[2...].joined(separator: "__")) (\(parts[1]))"
    }

    /// A command as one shell line; arguments with spaces are quoted so
    /// that their borders can be seen.
    static func commandLine(_ value: Any?) -> String? {
        if let line = value as? String { return line.isEmpty ? nil : line }
        guard let arguments = value as? [String], !arguments.isEmpty else { return nil }
        return arguments.map { argument in
            let plain = !argument.isEmpty && !argument.contains { $0.isWhitespace || "'\"\\$`|&;<>()*?".contains($0) }
            return plain ? argument : "'" + argument.replacingOccurrences(of: "'", with: "'\\''") + "'"
        }.joined(separator: " ")
    }

    /// Line breaks and other gaps become one space, so a reason can't set
    /// itself apart from the card. Nil when nothing is left.
    private static func oneLine(_ text: String) -> String? {
        let words = text.split(whereSeparator: \.isWhitespace)
        return words.isEmpty ? nil : visible(words.joined(separator: " "))
    }

    private static func lines(_ input: [String: Any]) -> String {
        input.keys.sorted().map { "\($0): \(text(input[$0]!))" }.joined(separator: "\n")
    }

    private static func text(_ value: Any) -> String {
        if let text = value as? String { return text }
        let data = try? JSONSerialization.data(
            withJSONObject: value, options: [.fragmentsAllowed, .sortedKeys, .withoutEscapingSlashes])
        return data.map { String(decoding: $0, as: UTF8.self) } ?? "\(value)"
    }

    /// Invisible characters spelled out: a direction override or a control
    /// character could make a command read as another one.
    static func visible(_ text: String) -> String {
        var shown = ""
        for scalar in text.unicodeScalars {
            switch scalar.properties.generalCategory {
            case .control where scalar == "\n" || scalar == "\t": shown.unicodeScalars.append(scalar)
            case .control, .format, .lineSeparator, .paragraphSeparator, .privateUse:
                shown += "⟨U+" + String(format: "%04X", scalar.value) + "⟩"
            default: shown.unicodeScalars.append(scalar)
            }
        }
        return shown
    }
}
