import Foundation
import GRDB
import Testing
import AitvarasAgents
@testable import AitvarasStore

struct CopilotProviderProfileTests {
    @Test func upgradedStoreKeepsExistingProvidersAndPersistsCopilotSelection() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("copilot-profile-test-\(UUID())", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let database = root.appendingPathComponent("store.sqlite")
        let claude = AgentProviderProfile(id: AgentProviderProfile.defaultClaudeID, name: "Test Claude")
        do {
            let before = Stores(db: try AitvarasDatabase(url: database, migrateThrough: "v55-configured-providers"))
            // The old profile migration soft-deletes its unused seed.
            try before.db.queue.write { db in try claude.save(db) }
        }
        let stores = Stores(db: try AitvarasDatabase(url: database))
        #expect(try stores.providerProfile(claude.choice)?.name == claude.name)
        let create = {
            try stores.createProviderProfile(kind: .copilot, name: "GitHub Copilot", stateDirectory: root,
                                             claudeDefaultDirectory: root.appendingPathComponent("unused"))
        }
        let profile = try create()
        #expect(profile.id == AgentProviderProfile.copilotID)
        #expect(profile.choice.id == "copilot" && profile.configDirectory == nil)
        #expect(profile.defaultModel == "auto")
        #expect(throws: AgentStoreError.identityConflict) { try create() }
        let (chat, session) = try agentStoreChat(stores, provider: .copilot)
        try stores.selectAgentChoice(profile.choice, chatID: chat.id, rememberRecent: true)
        #expect(try stores.agentSession(chatID: chat.id, choice: profile.choice) == session)
        #expect(try stores.value(forKey: "agent.lastProfile") == "copilot")
        #expect(AgentProviderChoice(id: "copilot:\(UUID())") == nil)
    }

    @Test func copilotSignInRequiresInstalledCLIAndFixtureRequiresIsolation() {
        let choice = AgentProviderChoice(provider: .copilot)
        var statuses: [AgentProviderChoice: AgentStatus] = [
            choice: .init(installed: false, authentication: .signedOut, capabilities: [])
        ]
        #expect(ChatSettings.signInProvider(for: choice, statuses: statuses) == nil)
        statuses[choice] = .init(installed: true, authentication: .signedOut, capabilities: [])
        #expect(ChatSettings.signInProvider(for: choice, statuses: statuses) == .copilot)
        statuses[choice] = .init(installed: true, authentication: .subscription, capabilities: [])
        #expect(ChatSettings.signInProvider(for: choice, statuses: statuses) == nil)

        let environment = ["AITVARAS_UI_TEST_MODE": "1", "AITVARAS_FAKE_COPILOT": "/tmp/fake-copilot"]
        #expect(AgentProviderLaunchPolicy.allows(.copilot, environment: environment, isolated: true))
        #expect(!AgentProviderLaunchPolicy.allows(.claude, environment: environment, isolated: true))
        #expect(!AgentProviderLaunchPolicy.allows(.codex, environment: environment, isolated: true))
        #expect(AgentProviderLaunchPolicy.executable(.copilot, environment: environment, isolated: true)?.path == "/tmp/fake-copilot")
        #expect(AgentProviderLaunchPolicy.executable(.copilot, environment: environment, isolated: false) == nil)
    }
}
