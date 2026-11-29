import Foundation

/// GitHub Copilot CLI over ACP. A private CLI profile owns browser login and
/// native session state. The subprocess always works in an empty directory.
public actor CopilotBackend: AgentBackend {
    public nonisolated let opensSignInBrowser = true
    private let executable: URL?
    private let environment: [String: String]
    private let configurationDirectory: URL
    private var signingIn = false

    public init(executable: URL? = nil, environment: [String: String] = ProcessInfo.processInfo.environment,
                configurationDirectory: URL) {
        self.executable = executable
        self.environment = environment
        self.configurationDirectory = configurationDirectory
    }

    private var binary: URL? {
        ProviderLocator.executable(for: .copilot, environment: environment,
                                   overrides: executable.map { [.copilot: $0] } ?? [:])
    }

    public func status() async throws -> AgentStatus {
        guard let binary else { return .init(installed: false, authentication: .signedOut, capabilities: []) }
        let authentication: AgentStatus.Authentication
        do {
            let run = try await open(binary: binary, resume: nil, instructions: "")
            try await run.shutdown()
            authentication = .subscription
        } catch AgentFailure.authRequired { authentication = .signedOut }
        catch AgentFailure.unsupported { authentication = .unsupported }
        catch is CancellationError { throw CancellationError() }
        catch { authentication = .unavailable }
        return .init(installed: true, authentication: authentication,
                     capabilities: authentication == .subscription ? [.thinking] : [])
    }

    public func signIn(onBrowserURL: @escaping @Sendable (URL) async -> Void) async throws {
        guard let binary else { throw AgentFailure.notInstalled }
        guard !signingIn else { throw AgentFailure.invalidTransition }
        signingIn = true
        defer { signingIn = false }
        let profile = try prepareProfile()
        // The CLI owns the browser and loopback redirect. Do not parse, open
        // a second time, log, or persist URLs from its terminal output.
        let result = try await OneShotProcess.run(executable: binary,
            arguments: ["login", "--web-flow", "--host", "https://github.com"],
            currentDirectory: profile.workspace, environment: profile.environment, timeout: .seconds(300))
        guard !result.timedOut else { throw ProviderSignInError.timedOut }
        guard result.exitCode == 0 else { throw AgentFailure.authRequired }
    }

    public func models() -> [AgentModel] { [.init(id: "auto", name: "Auto")] }

    public func start(_ configuration: AgentSessionConfiguration) async throws -> any AgentRun {
        guard !configuration.forkSession, configuration.resumeSessionAt == nil else { throw AgentFailure.unsupported }
        guard let binary else { throw AgentFailure.notInstalled }
        if let resume = configuration.resume {
            guard resume.provider == .copilot, resume.profile == "default", resume.host == "local",
                  CopilotRun.validSessionID(resume.nativeID) else { throw AgentFailure.invalidRequest }
        }
        return try await open(binary: binary, resume: configuration.resume, instructions: configuration.instructions)
    }

    public func listSessions(folder: URL, cursor: String?) throws -> AgentPage<AgentSessionSummary> {
        throw AgentFailure.unsupported
    }

    public func readHistory(session: AgentSessionID, cursor: String?) throws -> AgentPage<AgentEvent> {
        throw AgentFailure.unsupported
    }

    private func open(binary: URL, resume: AgentSessionID?, instructions: String) async throws -> CopilotRun {
        let profile = try prepareProfile()
        let run = CopilotRun(executable: binary, environment: profile.environment,
                             workspace: profile.workspace, instructions: instructions)
        do {
            try await run.open(resume: resume)
            return run
        } catch {
            await run.abort()
            throw error
        }
    }

    private func prepareProfile() throws -> (environment: [String: String], workspace: URL) {
        let files = FileManager.default
        let workspace = configurationDirectory.appendingPathComponent("workspace", isDirectory: true)
        let home = configurationDirectory.appendingPathComponent("home", isDirectory: true)
        let cache = configurationDirectory.appendingPathComponent("cache", isDirectory: true)
        let github = configurationDirectory.appendingPathComponent("gh", isDirectory: true)
        for directory in [configurationDirectory, workspace, home, cache, github] {
            try files.createDirectory(at: directory, withIntermediateDirectories: true,
                                      attributes: [.posixPermissions: 0o700])
            let values = try directory.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
            guard values.isDirectory == true, values.isSymbolicLink == false else { throw AgentFailure.unsupported }
        }
        // These files are owned by this integration. Configure the CLI explicitly
        // and avoid inheriting any terminal profile, shell startup or provider keys.
        let settings = home.appendingPathComponent("settings.json")
        try Data(#"{"disableAllHooks":true,"storeTokenPlaintext":false,"extensions.enabled":false}"#.utf8)
            .write(to: settings, options: .atomic)
        let providers = configurationDirectory.appendingPathComponent("providers.json")
        try Data("{}".utf8).write(to: providers, options: .atomic)
        try Data(#"{"mcpServers":{}}"#.utf8).write(to: home.appendingPathComponent("mcp-config.json"), options: .atomic)

        let systemVariables: Set<String> = ["HOME", "PATH", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "LC_ALL"]
        var child = environment.filter { systemVariables.contains($0.key) }
        child["COPILOT_HOME"] = home.path
        child["COPILOT_CACHE_HOME"] = cache.path
        child["COPILOT_PROVIDERS_CONFIG"] = providers.path
        child["GH_CONFIG_DIR"] = github.path
        child["COPILOT_DISABLE_LOGIN_SHELL_ENV"] = "1"
        child["COPILOT_AUTO_UPDATE"] = "false"
        child["COPILOT_PLUGIN_DIR_ONLY"] = "true"
        return (child, workspace)
    }
}
