import Foundation
import GRDB
import AitvarasCore
import AitvarasAgents
import CryptoKit

extension Stores: AgentConversationPersistence {
    public func conversationSource(chatID: UUID) throws -> AgentConversationSource {
        try db.queue.read { try Self.conversationSource(chatID: chatID, in: $0) }
    }
    public func conversationSource(chatID: UUID, messageID: UUID) throws -> AgentConversationSource {
        try db.queue.read { db in
            guard let entry = try AgentTranscriptEntry.fetchOne(db, key: messageID), entry.chatID == chatID,
                  let sessionID = entry.sessionID else { throw AgentConversationError.invalidMessage }
            return try Self.conversationSource(chatID: chatID, sessionID: sessionID, in: db)
        }
    }
    private static func conversationSource(chatID: UUID, sessionID: UUID? = nil, in db: Database) throws -> AgentConversationSource {
        var selected = try String.fetchOne(db, sql: "SELECT value FROM kv WHERE key = ?",
            arguments: ["agent.claudeProfile.\(chatID.uuidString)"]) ?? "default"
        if selected != "default" {
            if let id = UUID(uuidString: selected), let profile = try AgentProviderProfile.fetchOne(db, key: id), profile.kind == .claude, !profile.isDeleted {} else { selected = "default" }
        }
        let sessions = AgentChatSession.filter(Column("chatID") == chatID)
        let session: AgentChatSession?
        // A message names its own session (any provider, for editing #76);
        // otherwise the chat's selected Claude session.
        if let sessionID { session = try sessions.filter(Column("id") == sessionID).fetchOne(db) }
        else { session = try sessions.filter(Column("provider") == AgentProvider.claude.rawValue)
            .filter(Column("providerProfile") == selected).fetchOne(db) }
        guard let chat = try WorkspaceChat.fetchOne(db, key: chatID), chat.archivedAt == nil,
              try WorkspaceProject.fetchOne(db, key: chat.projectID)?.isVisible == true,
              let session else { throw AgentConversationError.unavailable }
        guard try AgentJournalTurn.filter(Column("chatID") == chatID)
            .filter(Column("state") == AgentJournalState.running.rawValue).fetchCount(db) == 0 else { throw AgentConversationError.busy }
        let owned = try AgentWorktree.fetchOne(db, key: chatID)
        let requested = try String.fetchOne(db, sql: "SELECT value FROM kv WHERE key = ?", arguments: ["agent.worktreeRequested.\(chatID.uuidString)"]) == "true"
        if requested || owned != nil { guard owned?.state == .ready else { throw AgentGitError.creationFailed } }
        let entries = try AgentTranscriptEntry.filter(Column("chatID") == chatID).filter(Column("isActive") == true)
            .order(Column("position")).fetchAll(db).filter { ["user", "assistant", "continued"].contains($0.kind) }
        var completed = Set<UUID>(), current: AgentJournalTurn?
        for entry in entries {
            if ["user", "continued"].contains(entry.kind) { current = try AgentJournalTurn.fetchOne(db, key: entry.id) }
            let payload = entry.payloadJSON.flatMap(JSONValue.parse)
            if let native = payload?["nativeHistory"] {
                if native["completed"]?.boolValue == true {
                    if let input = payload?["journalInputID"]?.stringValue.flatMap(UUID.init(uuidString:)) {
                        if try AgentJournalTurn.fetchOne(db, key: input)?.state == .completed { completed.insert(entry.id) }
                    } else { completed.insert(entry.id) }
                }
            } else if current?.state == .completed, current?.sessionID == entry.sessionID { completed.insert(entry.id) }
        }
        return .init(chatID: chatID, projectID: chat.projectID, title: chat.title, session: session,
            entries: entries, completedIDs: completed, worktree: owned)
    }

    public func createConversationFork(_ plan: AgentConversationForkPlan, chatID: UUID, directory: URL,
                                       additionalRoots: [URL]) throws {
        let tool = ToolDefinition(name: "fork", description: "Fork conversation", parametersJSON: "{}", risk: .reversibleWrite)
        guard AutonomyPolicy().verdict(for: tool, connectorID: "agent.conversation") == .allow else { throw AgentFailure.invalidRequest }
        try db.queue.write { db in
            guard try Self.conversationSource(chatID: plan.source.chatID, sessionID: plan.source.session.id, in: db) == plan.source else { throw AgentConversationError.invalidMessage }
            let conversation = Conversation(title: String(("Fork of " + plan.source.title).prefix(200)))
            try conversation.insert(db)
            let chat = WorkspaceChat(id: chatID, projectID: plan.source.projectID, localConversationID: conversation.id, title: conversation.title)
            try chat.insert(db)
            var session = plan.source.session
            session.id = UUID(); session.chatID = chatID; session.sessionID = nil
            session.forkOrigin = plan.origin; session.cwd = directory.path
            session.additionalRootsJSON = String(decoding: try JSONEncoder().encode(additionalRoots.map(\.path)), as: UTF8.self)
            try session.insert(db)
            if session.provider == .claude {
                try db.execute(sql: "INSERT INTO kv(key, value) VALUES (?, ?)",
                    arguments: ["agent.claudeProfile.\(chatID.uuidString)", session.providerProfile])
            }
            for (position, original) in plan.prefix.enumerated() {
                var entry = original
                entry.id = UUID(); entry.chatID = chatID; entry.position = position
                if plan.origin != nil, position < plan.nativePrefixCount, original.sessionID == plan.source.session.id { entry.sessionID = session.id }
                else { entry.sessionID = nil; entry.nativeMessageID = nil }
                let prior = original.payloadJSON.flatMap(JSONValue.parse)
                var wireDigest = prior?["forkWireDigest"] ?? .null
                if ["user", "continued"].contains(original.kind), let turn = try AgentJournalTurn.fetchOne(db, key: original.id),
                   turn.sessionID == original.sessionID, turn.delivery == .acknowledged {
                    wireDigest = turn.prompt.map { .string(Self.conversationWireDigest($0)) } ?? .null
                }
                entry.payloadJSON = JSONValue.object([
                    "composer": original.payloadJSON.flatMap(JSONValue.parse)?["composer"] ?? .null,
                    "nativeHistory": .object(["completed": .bool(plan.source.completedIDs.contains(original.id))]),
                    "forkInheritedForSession": .string(session.id.uuidString), "forkSourceEntryID": .string(original.id.uuidString),
                    "forkWireDigest": wireDigest
                ]).jsonString
                try entry.insert(db)
            }
            try db.execute(sql: "INSERT INTO kv(key,value) VALUES(?,?)", arguments: ["agent.provider.\(chatID.uuidString)", session.provider.rawValue])
            if plan.source.worktree != nil {
                try db.execute(sql: "INSERT INTO kv(key,value) VALUES(?,?)", arguments: ["agent.worktreeRequested.\(chatID.uuidString)", "true"])
            }
            try ActivityEvent(kind: .toolExecuted, connectorID: "agent.conversation", summary: "Fork conversation",
                detailJSON: JSONValue.object(["sourceChatID": .string(plan.source.chatID.uuidString), "chatID": .string(chatID.uuidString),
                    "projectID": .string(plan.source.projectID.uuidString), "risk": .string(ActionRisk.reversibleWrite.rawValue)]).jsonString).insert(db)
        }
    }

    public func replaceChatWithVersion(oldChatID: UUID, newChatID: UUID) throws {
        let tool = ToolDefinition(name: "editMessage", description: "Edit a sent message in place", parametersJSON: "{}", risk: .reversibleWrite)
        guard AutonomyPolicy().verdict(for: tool, connectorID: "agent.conversation") == .allow else { throw AgentFailure.invalidRequest }
        try db.queue.write { db in
            guard var old = try WorkspaceChat.fetchOne(db, key: oldChatID), old.archivedAt == nil,
                  var new = try WorkspaceChat.fetchOne(db, key: newChatID) else { throw AgentConversationError.unavailable }
            new.title = old.title; new.kind = old.kind; new.purpose = old.purpose
            try new.update(db)
            old.archivedAt = .now
            try old.update(db)
            try db.execute(sql: "INSERT INTO kv(key, value) VALUES (?, ?), (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                arguments: [Self.previousVersionKey(newChatID), oldChatID.uuidString, Self.nextVersionKey(oldChatID), newChatID.uuidString])
            try ActivityEvent(kind: .toolExecuted, connectorID: "agent.conversation", summary: "Edit message in place",
                detailJSON: JSONValue.object(["previousChatID": .string(oldChatID.uuidString), "chatID": .string(newChatID.uuidString),
                    "risk": .string(ActionRisk.reversibleWrite.rawValue)]).jsonString).insert(db)
        }
    }

    static func previousVersionKey(_ id: UUID) -> String { "chat.previousVersion.\(id.uuidString)" }
    static func nextVersionKey(_ id: UUID) -> String { "chat.nextVersion.\(id.uuidString)" }

    /// Every version of the chat that `id` belongs to, oldest first.
    public func chatVersions(of id: UUID) throws -> [UUID] {
        try db.queue.read { db in
            func link(_ key: String) throws -> UUID? {
                try String.fetchOne(db, sql: "SELECT value FROM kv WHERE key = ?", arguments: [key]).flatMap(UUID.init(uuidString:))
            }
            var versions = [id], seen: Set<UUID> = [id]
            var cursor = id
            while let previous = try link(Self.previousVersionKey(cursor)), seen.insert(previous).inserted {
                versions.insert(previous, at: 0); cursor = previous
            }
            cursor = id
            while let next = try link(Self.nextVersionKey(cursor)), seen.insert(next).inserted {
                versions.append(next); cursor = next
            }
            return versions
        }
    }

    /// Chats replaced by a newer version; the sidebar shows only the newest.
    public func replacedChatIDs() throws -> Set<UUID> {
        try db.queue.read { db in
            Set(try String.fetchAll(db, sql: "SELECT key FROM kv WHERE key LIKE 'chat.nextVersion.%'")
                .compactMap { UUID(uuidString: String($0.dropFirst("chat.nextVersion.".count))) })
        }
    }

    static func conversationWireDigest(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    public func finishConversationFork(chatID: UUID, worktree: AgentWorktree) throws {
        try db.queue.read { db in
            guard worktree.chatID == chatID, worktree.state == .ready,
                  try AgentWorktree.fetchOne(db, key: chatID) == worktree,
                  let session = try AgentChatSession.filter(Column("chatID") == chatID)
                    .filter(Column("provider") == AgentProvider.claude.rawValue).fetchOne(db),
                  session.cwd == worktree.worktreePath || session.cwd.hasPrefix(worktree.worktreePath + "/") else { throw AgentGitError.ownershipConflict }
        }
    }
}
