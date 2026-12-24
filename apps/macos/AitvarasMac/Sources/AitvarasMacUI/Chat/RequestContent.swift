import AitvarasCore
import Foundation

/// What an approval card says, read from a tool's name and input. Everything
/// in the input shows somewhere on the card: the user decides about all of it.
struct RequestContent: Equatable {
    var symbol = "wrench.adjustable"
    var title: String
    /// One secondary line: the agent's own reason, or the place.
    var reason: String?
    /// The whole command, in its terminal.
    var command: String?
    /// The rest of the input, in mono.
    var detail: String?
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

    var risky: Bool { alwaysRisky || !warnings.isEmpty || stopped != nil }

    /// The same request, stopped by the reviewer for `reason`, or not
    /// judged by it because of `unreviewed`.
    func stopped(_ reason: String?, unreviewed: String? = nil) -> RequestContent {
        var content = self
        content.stopped = reason.map(Self.visible).flatMap { $0.isEmpty ? nil : $0 }
        content.unreviewed = unreviewed.map(Self.visible).flatMap { $0.isEmpty ? nil : $0 }
        return content
    }

    /// `title` names the tool when nothing better is known; `detail` is its
    /// input as JSON, which can be cut off at the end.
    init(tool: String, title: String? = nil, summary: String, detail: String, warnings: [String]) {
        self.warnings = warnings
        let tool = Self.withoutAgent(tool)
        let name = Self.plainName(tool)
        // A connected tool always shows its own name.
        self.title = name == tool ? title ?? "Use \(name)" : "Use \(name)"
        let input = (try? JSONSerialization.jsonObject(with: Data(detail.utf8))) as? [String: Any]
        let outside = Self.outside.contains(tool)

        let hosts = tool.hasPrefix(Self.withHosts)
        if hosts { always = tool.contains(", ") ? "Always allow these hosts" : "Always allow this host" }

        if outside || hosts || Self.shells.contains(tool.lowercased()),
           var input, let line = Self.commandLine(input["command"] ?? input["cmd"]) {
            symbol = outside ? "exclamationmark.shield" : hosts ? "globe" : "terminal"
            self.title = outside ? "Run a command outside the sandbox" : hosts ? tool : "Run a command"
            alwaysRisky = outside
            command = Self.visible(line)
            input["command"] = nil
            // Both keys at once is odd: the second one stays in the detail.
            if line == Self.commandLine(input["cmd"]) { input["cmd"] = nil }
            for key in ["reason", "description"] {
                if reason == nil, let text = input[key] as? String, !text.isEmpty, !text.contains("\n") {
                    reason = Self.visible(text)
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
    private static let shells: Set = ["bash", "shell", "commandexecution"]
    /// The tool that leaves the sandbox: by its name, as the agents call
    /// it, and by its title, which is all the Activity pane knows.
    private static let outside: Set = [
        "run_outside_sandbox", "mcp__aitvaras__run_outside_sandbox", "Run a command outside the sandbox",
    ]

    /// How the title of a command with hosts of its own starts; they follow.
    private static let withHosts = "Run a command with access to "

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
