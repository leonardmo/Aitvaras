import Foundation

/// A provider-only MCP server definition (#89): one that lives in a CLI's own
/// settings for one account. "Use for all providers" turns it into an Aitvaras
/// server, so every provider and account gets it.
public struct AgentProviderMCPDefinition: Sendable, Equatable {
    public enum Transport: String, Sendable { case stdio, https }
    public let name: String
    public let transport: Transport
    public let command: String?
    public let arguments: [String]
    public let environment: [String: String]
    public let url: String?
    public let headers: [String: String]

    public init(name: String, transport: Transport, command: String? = nil, arguments: [String] = [],
                environment: [String: String] = [:], url: String? = nil, headers: [String: String] = [:]) {
        self.name = name; self.transport = transport; self.command = command; self.arguments = arguments
        self.environment = environment; self.url = url; self.headers = headers
    }

    /// Claude `{type, command, args, env, url, headers}` or Codex
    /// `{command, args, env, url, http_headers}`. SSE isn't brought over.
    public init?(name: String, json value: JSONValue) {
        guard let object = value.objectValue else { return nil }
        func strings(_ key: String) -> [String: String] {
            (object[key]?.objectValue ?? [:]).compactMapValues(\.stringValue)
        }
        let type = object["type"]?.stringValue
        if let command = object["command"]?.stringValue, !command.isEmpty, type == nil || type == "stdio" {
            self.init(name: name, transport: .stdio, command: command,
                      arguments: (object["args"]?.arrayValue ?? []).compactMap(\.stringValue), environment: strings("env"))
        } else if let url = object["url"]?.stringValue, url.lowercased().hasPrefix("https://"), type == nil || type == "http" {
            self.init(name: name, transport: .https, url: url, headers: strings("headers").merging(strings("http_headers")) { first, _ in first })
        } else { return nil }
    }

    /// Every env value and header becomes a Keychain secret: provider files
    /// often hold tokens there, and nothing secret may stay in plain files.
    public func settingsDraft(global: Bool, signIn: Bool) -> (draft: SettingsMCPDraft, secrets: [String: String]) {
        var draft = SettingsMCPDraft(name: name, label: name, transport: transport == .stdio ? .stdio : .https,
                                     auth: transport == .https && headers.isEmpty && signIn ? .oauth : .none, global: global)
        var secrets: [String: String] = [:]
        if transport == .stdio {
            draft.command = command; draft.arguments = arguments
            draft.secretEnvironment = environment.keys.sorted()
            secrets = environment
        } else {
            draft.url = url
            draft.secretHeaders = headers.keys.sorted()
            secrets = headers
        }
        return (draft, secrets)
    }

    /// The CLI command that removes the provider copy, so the server doesn't load twice.
    public static func removalHint(provider: AgentProvider, name: String) -> String {
        switch provider {
        case .claude: "claude mcp remove \(name)"
        case .codex: "codex mcp remove \(name)"
        case .copilot, .local: ""
        }
    }
}

extension ClaudeNativeHistory {
    /// User scope (`mcpServers`) or local scope (`projects[dir].mcpServers`) in `.claude.json`.
    static func providerServer(name: String, directory: URL?, claudeJSON: URL) -> AgentProviderMCPDefinition? {
        guard let data = try? Data(contentsOf: claudeJSON), data.count <= 64 * 1024 * 1024,
              let root = JSONValue.parse(String(decoding: data, as: UTF8.self)) else { return nil }
        // Claude keys projects by the real path (`/private/tmp/…`), which can
        // differ from the path the project was opened with (`/tmp/…`).
        if let directory {
            let written = directory.standardizedFileURL.path
            let real = realpath(written, nil).map { pointer in defer { free(pointer) }; return String(cString: pointer) }
            for key in [written, real].compactMap({ $0 }) {
                if let local = root["projects"]?[key]?["mcpServers"]?[name] { return AgentProviderMCPDefinition(name: name, json: local) }
            }
        }
        return root["mcpServers"]?[name].flatMap { AgentProviderMCPDefinition(name: name, json: $0) }
    }
}
