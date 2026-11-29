import Foundation

/// Only the new chat path uses this seam. Legacy client guards stay intact.
public enum AgentProviderLaunchPolicy {
    private static let fixtureKeys: [AgentProvider: String] = [
        .claude: "AITVARAS_FAKE_CLAUDE", .codex: "AITVARAS_FAKE_CODEX", .copilot: "AITVARAS_FAKE_COPILOT"
    ]

    public static func isTestConfiguration(environment: [String: String], isolated: Bool) -> Bool {
        isolated && (environment["AITVARAS_AGENT_TEST_PROVIDERS"] == "real"
            || fixtureKeys.values.contains { environment[$0] != nil })
    }
    public static func allowsProviders(environment: [String: String], isolated: Bool) -> Bool {
        isTestConfiguration(environment: environment, isolated: isolated)
            || (environment["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] != "1"
                && environment["AITVARAS_UI_TEST_MODE"] != "1"
                && environment["AITVARAS_AGENT_TEST_PROVIDERS"] == nil
                && !fixtureKeys.values.contains { environment[$0] != nil })
    }
    public static func executable(_ provider: AgentProvider, environment: [String: String], isolated: Bool) -> URL? {
        guard isolated, let key = fixtureKeys[provider], let path = environment[key],
              path.hasPrefix("/") else { return nil }
        return URL(fileURLWithPath: path)
    }
    public static func allows(_ provider: AgentProvider, environment: [String: String], isolated: Bool) -> Bool {
        if provider == .local { return true }
        guard allowsProviders(environment: environment, isolated: isolated) else { return false }
        if isTestConfiguration(environment: environment, isolated: isolated),
           environment["AITVARAS_AGENT_TEST_PROVIDERS"] != "real" {
            return executable(provider, environment: environment, isolated: isolated) != nil
        }
        return true
    }
}
