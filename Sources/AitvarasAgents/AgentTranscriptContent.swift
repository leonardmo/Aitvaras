import Foundation

/// Groups neighboring model updates and tool calls without moving actionable cards.
public enum AgentTranscriptRow: Identifiable, Equatable {
    case entry(AgentTranscriptEntry)
    case activity(id: UUID, entries: [AgentTranscriptEntry], isLive: Bool)

    public enum ID: Hashable, Sendable {
        case entry(UUID)
        case activity(UUID)
    }

    public var id: ID {
        switch self {
        case .entry(let entry): .entry(entry.id)
        case .activity(let id, _, _): .activity(id)
        }
    }

    public static func rows(_ entries: [AgentTranscriptEntry], activeInputID: UUID?) -> [Self] {
        var rows: [Self] = []
        var activity: [AgentTranscriptEntry] = []
        // Automatic continuation becomes visible only after the provider starts work.
        var isLive = entries.contains { $0.id == activeInputID }
        var canShowFinalReply = !isLive

        func flushActivity() {
            guard let first = activity.last else { return }
            rows.append(.activity(id: first.id, entries: Array(activity.reversed()), isLive: isLive))
            activity.removeAll()
        }

        for entry in entries.reversed() {
            switch entry.kind {
            case "tool", "hook":
                activity.append(entry)
                if entry.kind == "tool" { canShowFinalReply = false }
            case "thinking", "assistant":
                guard !entry.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
                let isCommentary = entry.payloadJSON.flatMap(JSONValue.parse)?["commentary"]?.boolValue == true
                if entry.kind == "assistant", !isLive, !isCommentary, canShowFinalReply {
                    flushActivity()
                    rows.append(.entry(entry))
                } else {
                    activity.append(entry)
                }
                if !isCommentary { canShowFinalReply = false }
            default:
                flushActivity()
                rows.append(.entry(entry))
                switch entry.kind {
                case "user", "wakeup", "continued", "automaticContinuation":
                    // A queued follow-up can be visible before the current turn ends.
                    if entry.id == activeInputID { isLive = false }
                    canShowFinalReply = !isLive
                case "stopped":
                    canShowFinalReply = false
                default:
                    break
                }
            }
        }
        flushActivity()
        return rows.reversed()
    }
}

/// Groups neighboring updates and tools in transcript order.
public struct AgentActivityStep: Identifiable, Equatable {
    public let id: UUID
    public let isToolActivity: Bool
    public private(set) var entries: [AgentTranscriptEntry]

    public static func group(_ entries: [AgentTranscriptEntry]) -> [Self] {
        var steps: [Self] = []
        for entry in entries {
            let isToolActivity = entry.kind == "tool" || entry.kind == "hook"
            if let last = steps.indices.last, steps[last].isToolActivity == isToolActivity {
                steps[last].entries.append(entry)
            } else {
                steps.append(.init(id: entry.id, isToolActivity: isToolActivity, entries: [entry]))
            }
        }
        return steps
    }

    /// Blank lines and repeated neighboring updates carry no information in a preview.
    public var updatePreview: String {
        var updates: [String] = []
        for entry in entries {
            let update = Self.preview(entry.text)
            if !update.isEmpty, updates.last != update { updates.append(update) }
        }
        return AgentTranscriptContent.bounded(updates.joined(separator: " "), limit: 680)
    }

    public static func preview(_ text: String) -> String {
        AgentTranscriptContent.bounded(text.split(whereSeparator: \.isWhitespace).joined(separator: " "), limit: 680)
    }
}

/// Presentation limits apply only to transcript copies, never provider replies.
public enum AgentTranscriptContent {
    public static let maximumBytes = 32_768
    public static let truncation = "\n… [truncated]"

    public static func shortHookReason(_ text: String) -> String {
        let line = text.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespaces) }
            .first { !$0.isEmpty } ?? ""
        let clean = String(line.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) })
        guard clean.utf8.count > 240 else { return clean }
        var result = "", bytes = 0
        for character in clean {
            guard bytes + character.utf8.count <= 237 else { break }
            result.append(character); bytes += character.utf8.count
        }
        return result + "…"
    }

    public static func bounded(_ text: String, limit: Int = maximumBytes) -> String {
        guard text.utf8.count > limit else { return text }
        let budget = max(0, limit - truncation.utf8.count)
        var result = "", size = 0
        for character in text {
            let bytes = character.utf8.count
            guard size + bytes <= budget else { break }
            result.append(character); size += bytes
        }
        return result + truncation
    }

    static func append(_ delta: String, to text: String) -> String {
        guard !text.hasSuffix(truncation) else { return text }
        return bounded(text + bounded(delta))
    }

    static func bounded(_ value: JSONValue) -> JSONValue {
        if case .string(let text) = value { return .string(bounded(text)) }
        let text = value.jsonString
        return text.utf8.count <= maximumBytes ? value : .string(bounded(text))
    }

    /// Hide protocol envelopes; show the actual command, file, and result.
    public static func display(_ value: JSONValue) -> String {
        switch value {
        case .null: return ""
        case .string(let text): return bounded(text)
        case .array(let values): return bounded(values.map(display).filter { !$0.isEmpty }.joined(separator: "\n"))
        case .object(let fields):
            if fields["type"]?.stringValue == "commandExecution", let exitCode = fields["exitCode"]?.int {
                let text = fields["aggregatedOutput"]?.stringValue ?? ""
                return bounded("Exit code: \(exitCode)" + (text.isEmpty ? "" : "\n" + text))
            }
            if let text = fields["aggregatedOutput"]?.stringValue { return bounded(text) }
            if fields["type"]?.stringValue == "text", let text = fields["text"]?.stringValue { return bounded(text) }
            let hidden: Set<String> = ["type", "id", "itemId", "threadId", "turnId", "startedAtMs", "completedAtMs", "status", "commandActions"]
            return bounded(fields.keys.sorted().filter { !hidden.contains($0) }.compactMap { key in
                let text = display(fields[key]!)
                return text.isEmpty ? nil : "\(key): \(text)"
            }.joined(separator: "\n"))
        default: return value.jsonString
        }
    }
}

/// Ephemeral Suggestion: the native request and its owner travel together.
/// Never restored from disk or executed through a connector.
public struct AgentApprovalSuggestion: Sendable, Equatable, Identifiable {
    public let chatID: UUID
    public let request: AgentRequest
    public var id: String { request.identity }
    public init(chatID: UUID, request: AgentRequest) { self.chatID = chatID; self.request = request }
}

extension AgentRequest {
    public var canAlwaysAllowInProject: Bool { AgentToolPolicy.canAlwaysAllow(self) }
    public var identity: String { "\(scope.runID.uuidString).\(id.encoded)" }
    public var presentation: AgentActionPresentation {
        switch kind {
        case .permission(let tool), .preToolUse(let tool): return AgentActionPresentation(tool: tool)
        case .permissions(let raw):
            let permissions = raw["permissions"] ?? .null
            var lines: [String] = []
            if permissions["network"]?["enabled"]?.boolValue == true { lines.append("Network access for this turn") }
            let files = permissions["fileSystem"] ?? .null
            for key in ["read", "write"] {
                for path in files[key]?.arrayValue ?? [] {
                    if let path = path.stringValue { lines.append("\(key.capitalized): \(path)") }
                }
            }
            for entry in files["entries"]?.arrayValue ?? [] {
                let path = entry["path"] ?? .null
                let location = path["path"]?.stringValue ?? path["pattern"]?.stringValue
                    ?? path["value"]?["kind"]?.stringValue ?? "requested location"
                lines.append("\((entry["access"]?.stringValue ?? "Access").capitalized): \(location)")
            }
            return .init(title: "Allow access for this turn?", detail: lines.isEmpty ? "Additional access requested" : lines.joined(separator: "\n"), reason: raw["reason"]?.stringValue)
        case .plan(let text): return .init(title: "Allow this plan?", detail: text)
        default: return .init(title: "Provider request", detail: "")
        }
    }
}

public struct AgentActionPresentation: Sendable, Equatable {
    public let title: String
    public let detail: String
    public let reason: String?
    public init(title: String, detail: String, reason: String? = nil) {
        self.title = title; self.detail = AgentTranscriptContent.bounded(detail)
        self.reason = reason.map { AgentTranscriptContent.bounded($0, limit: 2_048) }
    }
    public init(tool: AgentTool) {
        let input = tool.input
        let name = tool.name.lowercased()
        let command = input["command"]?.stringValue ?? input["command"]?.arrayValue?.compactMap(\.stringValue).joined(separator: " ")
        let path = input["file_path"]?.stringValue ?? input["filePath"]?.stringValue ?? input["path"]?.stringValue
        let paths = input["changes"]?.arrayValue?.compactMap { $0["path"]?.stringValue } ?? []
        let title: String
        let detail: String
        if let display = Self.mcpDisplayName(tool.name) {
            title = "Allow \(display)?"; detail = AgentTranscriptContent.display(input)
        } else if let command, !command.isEmpty {
            title = input["kind"]?.stringValue == "writeStdin" ? "Send input to command?" : "Run command?"
            let locations = (input["aitvarasWorkspaceResources"]?.arrayValue ?? []).compactMap { $0.stringValue }
            detail = ([Self.displayCommand(command)] + locations.map { "Outside workspace: " + $0 }).joined(separator: "\n")
        } else if let root = input["grantRoot"]?.stringValue {
            title = "Allow file changes?"
            detail = (["Write access under \(root) for this session"] + paths).joined(separator: "\n")
        } else if let path {
            title = ["write", "edit", "multiedit", "notebookedit", "filechange"].contains(name) ? "Change file?" : "Read file?"
            detail = path
        } else if !paths.isEmpty {
            title = "Change files?"; detail = paths.joined(separator: "\n")
        } else {
            title = "Allow \(tool.name)?"
            detail = name == "filechange" ? "File changes requested; the provider did not supply paths." : AgentTranscriptContent.display(input)
        }
        self.init(title: title, detail: detail, reason: AgentToolPolicy.criticalApprovalReason(tool) ?? input["reason"]?.stringValue)
    }
}


extension AgentActionPresentation {
    public static func mcpDisplayName(_ name: String) -> String? {
        guard name.hasPrefix("mcp__") else { return nil }
        let rest = String(name.dropFirst(5))
        guard let separator = rest.range(of: "__") else { return nil }
        let server = String(rest[..<separator.lowerBound]), tool = String(rest[separator.upperBound...])
        guard !server.isEmpty, !tool.isEmpty else { return nil }
        return server + " · " + tool
    }
    /// Presentation only: never changes the command sent to the CLI or the input
    /// retained in the expanded tool row. Reject extra arguments and shell syntax
    /// outside one plain quoted -lc argument rather than guessing at shell parsing.
    public static func displayCommand(_ command: String) -> String {
        let pattern = #"^(?:/(?:usr/)?bin/)?(?:zsh|bash|sh) -lc (?:'([^']*)'|"([^"\\$`]*)")$"#
        guard let regex = try? NSRegularExpression(pattern: pattern),
              let match = regex.firstMatch(in: command, range: NSRange(command.startIndex..., in: command)),
              match.range.length == command.utf16.count else { return command }
        for index in 1...2 {
            if let range = Range(match.range(at: index), in: command) { return String(command[range]) }
        }
        return command
    }

    public static func toolSummary(_ tool: AgentTool, finished: Bool, isError: Bool, completionUnconfirmed: Bool = false,
                                   turnCompletedNormally: Bool = false, isDenied: Bool = false) -> String {
        let name = tool.name.lowercased()
        let detail = toolDetail(tool).components(separatedBy: .newlines).first ?? ""
        if isDenied { return detail.isEmpty ? "Denied" : "Denied: \(detail)" }
        if completionUnconfirmed {
            if turnCompletedNormally { return detail.isEmpty ? tool.name : detail }
            return detail.isEmpty ? "Ended without a result" : "Ended without a result: \(detail)"
        }
        let verbs: (String, String, String)
        switch name {
        case "bash", "commandexecution": verbs = ("Running", "Ran", "Failed to run")
        case "read": verbs = ("Reading", "Read", "Failed to read")
        case "edit", "multiedit", "notebookedit", "filechange": verbs = ("Editing", "Edited", "Failed to edit")
        case "write": verbs = ("Writing", "Wrote", "Failed to write")
        case "question", "askuserquestion": verbs = ("Asked:", "Asked:", "Failed to ask:")
        case "grep", "glob": verbs = ("Searching for", "Searched for", "Failed to search for")
        case "list", "ls": verbs = ("Listing", "Listed", "Failed to list")
        case "webfetch": verbs = ("Fetching", "Fetched", "Failed to fetch")
        case "todo", "todowrite": verbs = ("Updating tasks", "Updated tasks", "Failed to update tasks")
        case "todoread": verbs = ("Reading tasks", "Read tasks", "Failed to read tasks")
        case "task": verbs = ("Delegating:", "Delegated:", "Failed to delegate:")
        default:
            let label = mcpDisplayName(tool.name) ?? tool.name
            verbs = ("Using \(label)", "Used \(label)", "Failed to use \(label)")
        }
        let verb = finished ? (isError ? verbs.2 : verbs.1) : verbs.0
        return detail.isEmpty ? verb : "\(verb) \(detail)"
    }

    private static func toolDetail(_ tool: AgentTool) -> String {
        let input = tool.input
        switch tool.name.lowercased() {
        case "question", "askuserquestion":
            let questions = input["questions"]?.arrayValue ?? []
            return questions.compactMap { $0["header"]?.stringValue ?? $0["question"]?.stringValue }.joined(separator: "; ")
        case "grep", "glob": return input["pattern"]?.stringValue ?? ""
        case "list", "ls": return input["path"]?.stringValue ?? "."
        case "webfetch": return input["url"]?.stringValue ?? ""
        case "todo", "todowrite", "todoread": return ""
        case "task": return input["description"]?.stringValue ?? ""
        default: return AgentActionPresentation(tool: tool).detail
        }
    }
}

public struct AgentToolHookPresentation: Identifiable, Sendable, Equatable {
    public enum Status: String, Sendable { case running, passed, blocked, failed }
    public let id: String
    public let name: String
    public let event: String
    public let status: Status
    public let reason: String?
    public var icon: String {
        switch status {
        case .running: "circle.dotted"
        case .passed: "checkmark.circle"
        case .blocked: "stop.circle.fill"
        case .failed: "exclamationmark.triangle.fill"
        }
    }
    public var statusLabel: String { status.rawValue.capitalized }
    public var eventLabel: String { event == "PreToolUse" ? "Pre" : event == "PostToolUse" ? "Post" : event }
    public var accessibilityLabel: String { name + " · " + statusLabel }

    init?(_ value: JSONValue) {
        guard let id = value["id"]?.stringValue ?? value["hookID"]?.stringValue,
              let name = value["name"]?.stringValue, let event = value["event"]?.stringValue else { return nil }
        // Keep the earlier explicit-tool payloads readable after upgrading.
        let legacy = value["phase"]?.stringValue
        let raw = value["status"]?.stringValue ?? (legacy == "success" ? "passed" : ["error", "interrupted"].contains(legacy ?? "") ? "failed" : legacy)
        guard let raw, let status = Status(rawValue: raw) else { return nil }
        self.id = id; self.name = name; self.event = event; self.status = status
        reason = value["reason"]?.stringValue.map(AgentTranscriptContent.shortHookReason)
    }
}

extension AgentTranscriptEntry {
    public var toolHooks: [AgentToolHookPresentation] {
        guard kind == "tool" else { return [] }
        return (payloadJSON.flatMap(JSONValue.parse)?["hooks"]?.arrayValue ?? []).compactMap(AgentToolHookPresentation.init)
    }
    public var blockedHookReason: String? {
        toolHooks.first { $0.status == .blocked && $0.reason?.isEmpty == false }?.reason
    }

    /// Only provider-confirmed command results contribute to the activity summary.
    public var commandOutcome: AgentCommandOutcome? {
        guard kind == "tool", let payload = payloadJSON.flatMap(JSONValue.parse),
              payload["finished"]?.boolValue == true,
              payload["completionUnconfirmed"]?.boolValue != true,
              payload["isDenied"]?.boolValue != true,
              let isError = payload["isError"]?.boolValue,
              AgentToolPolicy.isCommandExecution(.init(name: text, input: payload["input"] ?? .null))
        else { return nil }
        return isError ? .failed : .succeeded
    }

    public var toolPresentationIcon: String {
        let payload = payloadJSON.flatMap(JSONValue.parse)
        if payload?["isDenied"]?.boolValue == true { return "hand.raised" }
        if payload?["completionUnconfirmed"]?.boolValue == true {
            return payload?["turnCompletedNormally"]?.boolValue == true ? "terminal" : "questionmark.circle"
        }
        if payload?["isError"]?.boolValue == true { return "exclamationmark.circle" }
        return payload?["finished"]?.boolValue == true ? "checkmark.circle" : "terminal"
    }

    public var presentationIdentifier: String {
        if kind == "tool", let payload = payloadJSON.flatMap(JSONValue.parse),
           payload["finished"]?.boolValue == true, payload["isDenied"]?.boolValue != true {
            if payload["completionUnconfirmed"]?.boolValue == true { return "chat.tool.unconfirmed" }
            if payload["isError"]?.boolValue != true { return "chat.tool.completed" }
        }
        if kind == "importedHistory" { return "chat.importedHistory.\(id)" }
        if kind == "handover" { return "chat.handover.\(id)" }
        return "chat.entry.\(id)"
    }
}

public enum AgentCommandOutcome: Sendable, Equatable {
    case succeeded, failed
}
