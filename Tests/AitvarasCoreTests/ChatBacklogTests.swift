import Foundation
import Testing
import AitvarasAgents
import AitvarasStore

@Suite(.timeLimit(.minutes(1))) struct ChatBacklogTests {
    private func entry(_ kind: String, _ text: String, chat: UUID = UUID()) -> AgentTranscriptEntry {
        .init(chatID: chat, provider: .claude, kind: kind, text: text)
    }

    @Test func findMatchesEveryOccurrenceIgnoringCaseAndDiacritics() {
        let chat = UUID()
        let rows: [AgentTranscriptRow] = [
            .entry(entry("user", "Was ist ein Gradient? gradient!", chat: chat)),
            .activity(id: UUID(), entries: [entry("tool", "grep gradient", chat: chat)], isLive: false),
            .entry(entry("assistant", "Die Richtung des steilsten Anstiegs. Café", chat: chat)),
        ]
        #expect(ChatFind.matches(in: rows, query: "GRADIENT").count == 2)
        #expect(ChatFind.matches(in: rows, query: "gradient", options: .init(includeTools: true)).count == 3)
        #expect(ChatFind.matches(in: rows, query: "Gradient", options: .init(matchCase: true)).count == 1)
        #expect(ChatFind.matches(in: rows, query: "cafe").first?.rowID == rows[2].id)
        let tool = ChatFind.matches(in: rows, query: "grep", options: .init(includeTools: true))
        #expect(tool.first?.rowID == rows[1].id)
        #expect(ChatFind.matches(in: rows, query: "  ").isEmpty)
    }

    @Test func editInPlaceKeepsTheOldChatAsAnEarlierVersion() throws {
        let stores = try inMemoryStores()
        let project = try stores.createWorkspaceProject(title: "Synthetic project")
        let old = try stores.createWorkspaceChat(projectID: project.id, title: "Original title")
        let new = try stores.createWorkspaceChat(projectID: project.id, title: "Fork of Original title")
        try stores.replaceChatWithVersion(oldChatID: old.id, newChatID: new.id)
        #expect(try stores.workspaceChat(id: new.id)?.title == "Original title")
        #expect(try stores.workspaceChat(id: old.id)?.archivedAt != nil)
        #expect(try stores.chatVersions(of: new.id) == [old.id, new.id])
        #expect(try stores.chatVersions(of: old.id) == [old.id, new.id])
        #expect(try stores.replacedChatIDs() == [old.id])
        // An archived (already replaced) chat can't be replaced again.
        #expect(throws: (any Error).self) { try stores.replaceChatWithVersion(oldChatID: old.id, newChatID: new.id) }
    }

    @Test func leanSessionIsOptInPerProject() throws {
        let stores = try inMemoryStores()
        let project = UUID()
        #expect(try !stores.agentLeanSession(projectID: project))
        try stores.setAgentLeanSession(true, projectID: project)
        #expect(try stores.agentLeanSession(projectID: project))
        try stores.setAgentLeanSession(false, projectID: project)
        #expect(try !stores.agentLeanSession(projectID: project))
    }

    @Test func claudeHistoryFingerprintChangesOnlyWithTheFile() async throws {
        let fixture = try NativeHistoryFixture()
        defer { fixture.remove() }
        try fixture.write(records: [fixture.record("user", text: "Example question")])
        let backend = ClaudeBackend(environment: ["HOME": fixture.root.path, "PATH": ""],
                                    overrides: ["CLAUDE_CONFIG_DIR": fixture.root.path])
        let session = try #require(try await backend.listSessions(folder: fixture.root, cursor: nil).items.first).id
        let first = try #require(try await backend.historyFingerprint(session: session))
        #expect(try await backend.historyFingerprint(session: session) == first)
        _ = try await backend.readHistory(session: session, cursor: nil)
        #expect(try await backend.historyFingerprint(session: session) == first)
        try fixture.write(records: [fixture.record("user", text: "Example question"), fixture.record("user", text: "Another", id: "second")])
        let second = try await backend.historyFingerprint(session: session)
        #expect(second != nil && second != first)
        // The cache never serves the old parse for the changed file.
        #expect(try await backend.readHistory(session: session, cursor: nil).items.count == 2)
    }
}

@Suite(.timeLimit(.minutes(1))) struct ProviderMCPReachTests {
    @Test func providerDefinitionsBecomeAitvarasDraftsWithKeychainSecrets() throws {
        let stdio = try #require(AgentProviderMCPDefinition(name: "notes", json: JSONValue.parse(
            #"{"type":"stdio","command":"npx","args":["-y","notes-mcp"],"env":{"NOTES_TOKEN":"example-token"}}"#)!))
        let (draft, secrets) = stdio.settingsDraft(global: true, signIn: false)
        #expect(draft.transport == .stdio && draft.command == "npx" && draft.arguments == ["-y", "notes-mcp"])
        #expect(draft.environment.isEmpty && draft.secretEnvironment == ["NOTES_TOKEN"] && secrets == ["NOTES_TOKEN": "example-token"])
        #expect(draft.global)

        let remote = try #require(AgentProviderMCPDefinition(name: "docs", json: JSONValue.parse(
            #"{"url":"https://mcp.example.com/mcp","http_headers":{"Authorization":"Bearer example"}}"#)!))
        let (https, headers) = remote.settingsDraft(global: false, signIn: true)
        #expect(https.transport == .https && https.url == "https://mcp.example.com/mcp" && https.auth == .none)
        #expect(https.secretHeaders == ["Authorization"] && headers["Authorization"] == "Bearer example")
        let oauth = try #require(AgentProviderMCPDefinition(name: "oauth", json: .object(["type": .string("http"), "url": .string("https://mcp.example.com")])))
        #expect(oauth.settingsDraft(global: true, signIn: true).draft.auth == .oauth)
        #expect(AgentProviderMCPDefinition(name: "legacy", json: .object(["type": .string("sse"), "url": .string("https://x.example")])) == nil)
        #expect(AgentProviderMCPDefinition(name: "plain", json: .object(["url": .string("http://x.example")])) == nil)
    }

    @Test func claudeUserAndLocalScopeAreReadFromTheAccountsClaudeJSON() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("claude-json-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let project = root.appendingPathComponent("project")
        try #"{"mcpServers":{"user-only":{"command":"user-cmd"}},"projects":{"\#(project.path)":{"mcpServers":{"local-only":{"command":"local-cmd"}}}}}"#
            .write(to: root.appendingPathComponent(".claude.json"), atomically: true, encoding: .utf8)
        let backend = ClaudeBackend(environment: ["HOME": root.path, "PATH": ""], overrides: ["CLAUDE_CONFIG_DIR": root.path])
        #expect(try await backend.providerServerDefinition(name: "user-only", directory: nil)?.command == "user-cmd")
        #expect(try await backend.providerServerDefinition(name: "local-only", directory: project)?.command == "local-cmd")
        #expect(try await backend.providerServerDefinition(name: "local-only", directory: nil) == nil)
    }

    @Test func claudeLocalScopeIsFoundThroughASymlinkedProjectPath() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("claude-json-\(UUID())")
        let real = root.appendingPathComponent("real"), linked = root.appendingPathComponent("linked")
        try FileManager.default.createDirectory(at: real, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: linked, withDestinationURL: real)
        defer { try? FileManager.default.removeItem(at: root) }
        let key = try #require(realpath(real.path, nil).map { p in defer { free(p) }; return String(cString: p) })
        try #"{"projects":{"\#(key)":{"mcpServers":{"local-only":{"command":"local-cmd"}}}}}"#
            .write(to: root.appendingPathComponent(".claude.json"), atomically: true, encoding: .utf8)
        let backend = ClaudeBackend(environment: ["HOME": root.path, "PATH": ""], overrides: ["CLAUDE_CONFIG_DIR": root.path])
        #expect(try await backend.providerServerDefinition(name: "local-only", directory: linked)?.command == "local-cmd")
    }

    @Test func sharedLinksAppearingLaterAreLinkedAndRealFilesFlagged() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("claude-links-\(UUID())").resolvingSymlinksInPath()
        let main = root.appendingPathComponent("main"), account = root.appendingPathComponent("account")
        for directory in [main, account] {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        }
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: main.appendingPathComponent("skills"), withIntermediateDirectories: true)
        try "{}".write(to: main.appendingPathComponent("settings.json"), atomically: true, encoding: .utf8)
        try "own".write(to: account.appendingPathComponent("settings.json"), atomically: true, encoding: .utf8)
        let blocked = try ClaudeProfileDirectory.syncSharedLinks(directory: account, defaultDirectory: main)
        #expect(blocked == ["settings.json"])
        #expect(try FileManager.default.destinationOfSymbolicLink(atPath: account.appendingPathComponent("skills").path)
                == main.appendingPathComponent("skills").path)
        #expect(try String(contentsOf: account.appendingPathComponent("settings.json"), encoding: .utf8) == "own")
        // Idempotent.
        #expect(try ClaudeProfileDirectory.syncSharedLinks(directory: account, defaultDirectory: main) == ["settings.json"])
    }
}

@Suite struct TurnDurationTests {
    @Test func durationText() {
        #expect(AgentTurnTime.text(4.9) == "4s")
        #expect(AgentTurnTime.text(72) == "1m 12s")
        #expect(AgentTurnTime.text(3_780) == "1h 3m")
        #expect(AgentTurnTime.text(-3) == "0s")
    }
}

@Suite struct ClaudeCompactionHistoryTests {
    @Test func compactionKeepsEarlierTurnsAndHidesTheSummary() async throws {
        let fixture = try NativeHistoryFixture()
        defer { fixture.remove() }
        func record(_ type: String, _ id: String, parent: String?, text: String?, extra: [String: JSONValue] = [:]) -> JSONValue {
            var value: [String: JSONValue] = ["type": .string(type), "uuid": .string(id), "sessionId": .string(fixture.id),
                                              "cwd": .string(fixture.root.path), "version": .string("2.1.300")]
            if let parent { value["parentUuid"] = .string(parent) }
            if let text { value["message"] = .object(["role": .string(type), "content": .string(text)]) }
            return .object(value.merging(extra) { _, new in new })
        }
        try fixture.write(records: [
            record("user", "q1", parent: nil, text: "First question"),
            record("assistant", "a1", parent: "q1", text: "First answer"),
            record("system", "boundary", parent: nil, text: nil,
                   extra: ["subtype": .string("compact_boundary"), "logicalParentUuid": .string("a1")]),
            record("user", "summary", parent: "boundary", text: "This session is being continued…",
                   extra: ["isCompactSummary": .bool(true), "isVisibleInTranscriptOnly": .bool(true)]),
            record("user", "q2", parent: "summary", text: "Second question"),
            record("assistant", "a2", parent: "q2", text: "Second answer"),
        ])
        let page = try fixture.reader.history(session: fixture.session, cursor: nil)
        let texts = page.items.compactMap { event -> String? in
            if case .message(_, _, let text) = event.kind { return text }
            return nil
        }
        #expect(texts == ["First question", "First answer", "Second question", "Second answer"])
    }
}
