import Foundation
import GRDB
import AitvarasCore
import AitvarasAgents

/// Single SQLite database for everything Aitvaras persists: activity log,
/// memories, chats, RAG index, suggestions, connector state.
/// Column names match Swift property names exactly — no mapping layer.
public final class AitvarasDatabase: Sendable {
    public let queue: DatabaseQueue

    /// Default on-disk location: `<state dir>/aitvaras.sqlite` — the state dir
    /// is `~/Library/Application Support/Aitvaras` unless `AITVARAS_STATE_DIR`
    /// relocates the whole profile (testing seam, see AitvarasPaths).
    public static func defaultURL() throws -> URL {
        // Isolated profiles must never inspect or mutate the user's real state.
        if !AitvarasPaths.isIsolated {
            let result = try LegacyStateMigrator.migrateIfNeeded()
            if result == .conflict {
                throw LegacyStateMigrationError.conflictingProfiles
            }
        }
        return AitvarasPaths.databaseURL
    }

    public convenience init() throws {
        try self.init(url: Self.defaultURL())
    }

    /// Pass `nil` for an in-memory database (tests).
    public convenience init(url: URL?) throws {
        try self.init(url: url, migrateThrough: nil)
    }

    init(url: URL?, migrateThrough: String?) throws {
        var config = Configuration()
        config.foreignKeysEnabled = true
        if let url {
            queue = try DatabaseQueue(path: url.path, configuration: config)
        } else {
            queue = try DatabaseQueue(configuration: config)
        }
        if let migrateThrough { try migrator.migrate(queue, upTo: migrateThrough) }
        else { try migrator.migrate(queue) }
    }

    private var migrator: DatabaseMigrator {
        var m = DatabaseMigrator()
        m.registerMigration("v1") { db in
            try db.create(table: "activityEvent") { t in
                t.primaryKey("id", .text)
                t.column("kind", .text).notNull()
                t.column("timestamp", .datetime).notNull().indexed()
                t.column("connectorID", .text)
                t.column("summary", .text).notNull()
                t.column("detailJSON", .text)
                t.column("causedBy", .text).indexed()
                t.column("sourceID", .text).indexed()
            }
            try db.create(table: "memory") { t in
                t.primaryKey("id", .text)
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull()
                t.column("content", .text).notNull()
                t.column("category", .text).notNull()
                t.column("archived", .boolean).notNull().defaults(to: false)
            }
            try db.create(table: "kv") { t in
                t.primaryKey("key", .text)
                t.column("value", .text).notNull()
            }
            try db.create(table: "conversation") { t in
                t.primaryKey("id", .text)
                t.column("title", .text).notNull()
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull().indexed()
            }
            try db.create(table: "storedMessage") { t in
                t.primaryKey("id", .text)
                t.column("conversationID", .text).notNull().indexed()
                    .references("conversation", onDelete: .cascade)
                t.column("role", .text).notNull()
                t.column("content", .text).notNull()
                t.column("createdAt", .datetime).notNull()
                t.column("metadataJSON", .text)
            }
            try db.create(table: "ragDocument") { t in
                t.primaryKey("id", .text)
                t.column("source", .text).notNull().indexed()   // e.g. "studium", "projects"
                t.column("path", .text).notNull().unique()
                t.column("mtime", .double).notNull()
                t.column("contentHash", .text).notNull()
            }
            try db.create(table: "ragChunk") { t in
                t.primaryKey("id", .text)
                t.column("documentID", .text).notNull().indexed()
                    .references("ragDocument", onDelete: .cascade)
                t.column("ord", .integer).notNull()
                t.column("text", .text).notNull()
                t.column("context", .text)                      // e.g. heading path / symbol
                t.column("embedding", .blob)
            }
            try db.execute(sql: """
                CREATE VIRTUAL TABLE ragFTS USING fts5(chunkID UNINDEXED, text)
                """)
            try db.create(table: "seenItem") { t in
                t.column("connectorID", .text).notNull()
                t.column("itemID", .text).notNull()
                t.column("seenAt", .datetime).notNull()
                t.primaryKey(["connectorID", "itemID"])
            }
            try db.create(table: "suggestion") { t in
                t.primaryKey("id", .text)
                t.column("createdAt", .datetime).notNull().indexed()
                t.column("title", .text).notNull()
                t.column("detail", .text).notNull()
                t.column("connectorID", .text).notNull()
                t.column("toolName", .text).notNull()
                t.column("argumentsJSON", .text).notNull()
                t.column("status", .text).notNull().defaults(to: "pending") // pending/accepted/rejected/executed/failed
                t.column("causedBy", .text)                                 // activity event id
            }
        }
        m.registerMigration("v2-goals") { db in
            try db.create(table: "goal") { t in
                t.primaryKey("id", .text)
                t.column("day", .text).notNull().indexed()   // "2026-07-06" local
                t.column("text", .text).notNull()
                t.column("done", .boolean).notNull().defaults(to: false)
                t.column("createdAt", .datetime).notNull()
            }
        }
        // D12 v2 — structured, bi-temporal memory (MASTERPLAN §9). Facts +
        // entities + a curiosity queue. The flat `memory` table (v1) stays for
        // backward compat; PromptBuilder prefers facts and falls back to it.
        m.registerMigration("v3-knowledge") { db in
            try db.create(table: "memoryFact") { t in
                t.primaryKey("id", .text)
                t.column("text", .text).notNull()
                t.column("entitiesText", .text).notNull().defaults(to: "")
                t.column("kind", .text).notNull()
                t.column("importance", .integer).notNull().defaults(to: 5)
                t.column("confidence", .double).notNull().defaults(to: 0.8)
                t.column("source", .text).notNull()
                t.column("createdAt", .datetime).notNull()
                t.column("validFrom", .datetime).notNull()
                t.column("validTo", .datetime).indexed()      // NULL = currently valid
                t.column("supersededBy", .text)
                t.column("lastAccessed", .datetime).notNull()
                t.column("sourceEpisodesJSON", .text)
                t.column("embedding", .blob)
            }
            try db.create(table: "memoryEntity") { t in
                t.primaryKey("id", .text)
                t.column("name", .text).notNull().indexed()
                t.column("kind", .text).notNull()
                t.column("summary", .text).notNull().defaults(to: "")
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull()
            }
            try db.create(table: "memoryFactEntity") { t in
                t.column("factID", .text).notNull()
                    .references("memoryFact", onDelete: .cascade)
                t.column("entityID", .text).notNull()
                    .references("memoryEntity", onDelete: .cascade)
                t.primaryKey(["factID", "entityID"])
            }
            try db.create(table: "curiosityQuestion") { t in
                t.primaryKey("id", .text)
                t.column("text", .text).notNull()
                t.column("motivation", .text).notNull().defaults(to: "")
                t.column("expectedValue", .integer).notNull().defaults(to: 5)
                t.column("status", .text).notNull().defaults(to: "open").indexed()
                t.column("createdAt", .datetime).notNull()
                t.column("answeredAt", .datetime)
            }
            try db.execute(sql: """
                CREATE VIRTUAL TABLE factFTS USING fts5(factID UNINDEXED, text)
                """)
        }
        // O7 quarantine column + one-time import of legacy flat memories into
        // the fact layer (without this, existing memories silently stop
        // appearing the moment the first fact exists — see AgentLoop fallback).
        m.registerMigration("v4-memory-import") { db in
            try db.alter(table: "memoryFact") { t in
                t.add(column: "needsReview", .boolean).notNull().defaults(to: false)
            }
            let legacy = try Row.fetchAll(
                db, sql: "SELECT content, category, createdAt, updatedAt FROM memory WHERE archived = 0")
            for row in legacy {
                let content: String = row["content"]
                let category: String = row["category"]
                let createdAt: Date = row["createdAt"]
                let updatedAt: Date = row["updatedAt"]
                let kind = switch category {
                case "preference": "preference"
                case "person": "biography"
                default: "biography"
                }
                let id = UUID()
                // UUIDs bind as GRDB's native encoding here (never .uuidString
                // in a value position); the FTS mirror keys on text on purpose.
                try db.execute(sql: """
                    INSERT INTO memoryFact
                        (id, text, entitiesText, kind, importance, confidence, source,
                         createdAt, validFrom, validTo, supersededBy, lastAccessed,
                         sourceEpisodesJSON, embedding, needsReview)
                    VALUES (?, ?, '', ?, 6, 0.9, 'extracted', ?, ?, NULL, NULL, ?, NULL, NULL, 0)
                    """, arguments: [id, content, kind, createdAt, createdAt, updatedAt])
                try db.execute(sql: "INSERT INTO factFTS(factID, text) VALUES(?, ?)",
                               arguments: [id.uuidString, content])
            }
            // Legacy rows stay for rollback safety but leave the prompt path.
            try db.execute(sql: "UPDATE memory SET archived = 1")
        }
        // F12 capture sessions: text only, never media.
        m.registerMigration("v5-capture") { db in
            try db.create(table: "captureRecord") { t in
                t.primaryKey("id", .text)
                t.column("startedAt", .datetime).notNull().indexed()
                t.column("endedAt", .datetime).notNull()
                t.column("title", .text).notNull()
                t.column("scope", .text).notNull()
                t.column("audio", .text).notNull()
                t.column("consentConfirmed", .boolean).notNull()
                t.column("transcript", .text).notNull()
                t.column("summary", .text).notNull().defaults(to: "")
                t.column("summaryPending", .boolean).notNull().defaults(to: false)
            }
        }
        m.registerMigration("v6-held-notifications") { db in
            try db.create(table: "heldNotification") { t in
                t.primaryKey("id", .text)
                t.column("title", .text).notNull()
                t.column("body", .text).notNull()
                t.column("createdAt", .datetime).notNull().indexed()
            }
        }
        m.registerMigration("v7-phone-notification-outbox") { db in
            try db.create(table: "phoneNotificationOutbox") { t in
                t.primaryKey("id", .text)
                t.column("text", .text).notNull()
                t.column("createdAt", .datetime).notNull().indexed()
                t.column("attempts", .integer).notNull().defaults(to: 0)
                t.column("nextAttemptAt", .datetime).notNull().indexed()
                t.column("causedBy", .text).notNull()
                t.column("sourceID", .text)
                t.column("queueEventID", .text).notNull()
                    .references("activityEvent", onDelete: .cascade)
            }
        }
        m.registerMigration("v8-message-trust") { db in
            try db.create(table: "trustedMessageSource") { t in
                t.primaryKey("id", .text)
                t.column("kind", .text).notNull()
                t.column("value", .text).notNull()
                // Empty for email rules; required for notification labels.
                t.column("applicationID", .text).notNull().defaults(to: "")
                t.column("label", .text).notNull()
                t.column("createdAt", .datetime).notNull().indexed()
                t.uniqueKey(["kind", "value", "applicationID"])
            }
            try db.create(table: "messageSourceObservation") { t in
                t.primaryKey("id", .text)
                t.column("connectorID", .text).notNull()
                t.column("kind", .text).notNull()
                t.column("value", .text).notNull()
                t.column("applicationID", .text).notNull().defaults(to: "")
                t.column("displayName", .text).notNull()
                t.column("domain", .text)
                t.column("canApproveExactSender", .boolean).notNull()
                t.column("firstSeenAt", .datetime).notNull()
                t.column("lastSeenAt", .datetime).notNull().indexed()
                t.column("messageCount", .integer).notNull().defaults(to: 1)
                t.column("dismissedAt", .datetime)
                t.uniqueKey(["kind", "value", "applicationID"])
            }
        }
        // News is deliberately isolated from activity, conversations, memory
        // and RAG. External article text can therefore never become a user
        // fact through nightly consolidation merely because it appeared in a
        // feed. Topics cascade only into their own bounded article cache.
        m.registerMigration("v9-news-feed") { db in
            try db.create(table: "newsTopic") { t in
                t.primaryKey("id", .text)
                t.column("name", .text).notNull()
                t.column("query", .text).notNull()
                t.column("importance", .integer).notNull().defaults(to: 3)
                t.column("refreshIntervalMinutes", .integer).notNull().defaults(to: 1440)
                t.column("isEnabled", .boolean).notNull().defaults(to: true)
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull()
                t.column("lastFetchedAt", .datetime).indexed()
            }
            try db.create(table: "newsArticle") { t in
                t.primaryKey("id", .text)
                t.column("topicID", .text).notNull().indexed()
                    .references("newsTopic", onDelete: .cascade)
                t.column("title", .text).notNull()
                t.column("sourceName", .text).notNull()
                t.column("sourceDomain", .text).notNull()
                t.column("url", .text).notNull()
                t.column("summary", .text).notNull().defaults(to: "")
                t.column("imageURL", .text)
                t.column("publishedAt", .datetime).notNull().indexed()
                t.column("fetchedAt", .datetime).notNull()
                t.column("qualityScore", .double).notNull()
                t.column("corroborationCount", .integer).notNull().defaults(to: 1)
                t.column("supportingSourcesJSON", .text).notNull().defaults(to: "[]")
                t.column("isRead", .boolean).notNull().defaults(to: false)
                t.uniqueKey(["topicID", "url"])
            }
        }
        // Deterministic command shortcuts and approval-gated schedules. Raw
        // observations stay local, are bounded to 90 days by the store, and
        // contain only the user's command plus the fixed tool path—not model
        // reasoning or connector output.
        m.registerMigration("v10-command-routines") { db in
            try db.create(table: "commandObservation") { t in
                t.primaryKey("id", .text)
                t.column("occurredAt", .datetime).notNull().indexed()
                t.column("phrase", .text).notNull()
                t.column("normalizedPhrase", .text).notNull().indexed()
                t.column("channel", .text).notNull()
                t.column("executionMode", .text).notNull()
                t.column("stepsJSON", .text).notNull()
                t.column("workflowSignature", .text).notNull().indexed()
            }
            try db.create(table: "commandRoutine") { t in
                t.primaryKey("id", .text)
                t.column("title", .text).notNull()
                t.column("triggerKind", .text).notNull().indexed()
                t.column("phrasesJSON", .text).notNull().defaults(to: "[]")
                t.column("scheduleMinuteOfDay", .integer)
                t.column("scheduleWeekdayMask", .integer)
                t.column("stepsJSON", .text).notNull()
                t.column("status", .text).notNull().indexed()
                t.column("evidenceCount", .integer).notNull().defaults(to: 0)
                t.column("explanation", .text).notNull().defaults(to: "")
                t.column("dedupeKey", .text).notNull().unique()
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull().indexed()
                t.column("lastRunAt", .datetime)
                t.column("lastRunSlot", .text)
                t.column("runCount", .integer).notNull().defaults(to: 0)
            }
        }
        // Provider-neutral cloud CLI accounting plus optional review metadata
        // for deterministic shortcut and automation candidates. No prompt,
        // response, memory text or connector argument is persisted here.
        m.registerMigration("v11-cloud-agents") { db in
            try db.create(table: "cloudUsage") { t in
                t.primaryKey("id", .text)
                t.column("timestamp", .datetime).notNull().indexed()
                t.column("feature", .text).notNull().indexed()
                t.column("provider", .text).notNull().indexed()
                t.column("durationMilliseconds", .integer).notNull()
                t.column("inputCharacters", .integer).notNull()
                t.column("inputTokens", .integer)
                t.column("outputTokens", .integer)
                t.column("reportedCostUSD", .double)
                t.column("succeeded", .boolean).notNull().indexed()
                t.column("dataCategoriesJSON", .text).notNull()
                t.column("policyVersion", .text).notNull()
                t.column("failureKind", .text)
            }
            try db.alter(table: "commandRoutine") { t in
                t.add(column: "reviewProvider", .text)
                t.add(column: "reviewedAt", .datetime)
                t.add(column: "reviewSummary", .text)
            }
        }
        // Metadata-only accounting for on-device MLX/Ollama/Apple inference.
        // Token counts are exact when the engine exposes them and explicitly
        // marked estimated otherwise.
        m.registerMigration("v12-local-model-usage") { db in
            try db.create(table: "localModelUsage") { t in
                t.primaryKey("id", .text)
                t.column("timestamp", .datetime).notNull().indexed()
                t.column("engine", .text).notNull().indexed()
                t.column("tier", .text).notNull().indexed()
                t.column("durationMilliseconds", .integer).notNull()
                t.column("inputTokens", .integer).notNull()
                t.column("outputTokens", .integer).notNull()
                t.column("isEstimated", .boolean).notNull()
                t.column("succeeded", .boolean).notNull().indexed()
                t.column("failureKind", .text)
            }
        }
        // Operational metadata is additive: existing audit history and all
        // installation settings remain untouched, and no work is replayed.
        m.registerMigration("v13-activity-monitoring") { db in
            try db.alter(table: "activityEvent") { t in
                t.add(column: "runID", .text).indexed()
            }
            try db.create(table: "activityRun") { t in
                t.primaryKey("id", .text)
                t.column("parentID", .text).indexed()
                t.column("referenceID", .text).indexed()
                t.column("category", .text).notNull().indexed()
                t.column("trigger", .text).notNull()
                t.column("state", .text).notNull().indexed()
                t.column("title", .text).notNull()
                t.column("stage", .text)
                t.column("progressCompleted", .integer)
                t.column("progressTotal", .integer)
                t.column("startedAt", .datetime).notNull().indexed()
                t.column("updatedAt", .datetime).notNull()
                t.column("finishedAt", .datetime)
                t.column("provider", .text)
                t.column("executionLocation", .text)
                t.column("dataAccess", .text)
                t.column("dataDestination", .text)
                t.column("outcome", .text)
            }
            try db.create(table: "serviceStatus") { t in
                t.primaryKey("id", .text)
                t.column("name", .text).notNull()
                t.column("configured", .boolean).notNull()
                t.column("enabled", .boolean).notNull()
                t.column("paused", .boolean).notNull()
                t.column("stage", .text)
                t.column("lastAttempt", .datetime)
                t.column("lastSuccess", .datetime)
                t.column("nextOpportunity", .datetime)
                t.column("problem", .text)
                t.column("counterDay", .text)
                t.column("dailyChecks", .integer).notNull().defaults(to: 0)
                t.column("dailySuccesses", .integer).notNull().defaults(to: 0)
            }
        }
        m.registerMigration("v14-service-check-summaries") { db in
            try db.create(table: "serviceCheckSummary") { t in
                t.primaryKey("id", .text)
                t.column("serviceID", .text).notNull().indexed()
                t.column("name", .text).notNull()
                t.column("day", .text).notNull().indexed()
                t.column("checks", .integer).notNull()
                t.column("successes", .integer).notNull()
                t.column("lastAttempt", .datetime).notNull().indexed()
                t.column("lastSuccess", .datetime)
                t.uniqueKey(["serviceID", "day"])
            }
        }
        m.registerMigration("v15-activity-review") { db in
            try db.alter(table: "activityRun") { t in
                t.add(column: "acknowledgedAt", .datetime)
            }
        }
        m.registerMigration("v16-activity-stages") { db in
            try db.create(table: "activityRunStep") { t in
                t.primaryKey("id", .text)
                t.column("runID", .text).notNull().indexed()
                t.column("timestamp", .datetime).notNull()
                t.column("stage", .text).notNull()
                t.column("state", .text).notNull()
            }
        }
        // Additive workspace metadata. Existing conversations, settings and
        // knowledge are deliberately neither assigned nor rewritten.
        m.registerMigration("v17-workspaces") { db in
            try db.create(table: "workspaceProject") { t in
                t.primaryKey("id", .text)
                t.column("title", .text).notNull()
                t.column("instructions", .text).notNull().defaults(to: "")
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull()
                t.column("isVisible", .boolean).notNull().defaults(to: true)
                t.column("allowsCloud", .boolean).notNull().defaults(to: false)
            }
            try db.create(table: "workspaceFolder") { t in
                t.primaryKey("id", .text)
                t.column("projectID", .text).notNull().indexed().references("workspaceProject", onDelete: .restrict)
                t.column("path", .text).notNull()
                t.column("access", .text).notNull().check { $0 == "readOnly" || $0 == "readWrite" }
                t.uniqueKey(["projectID", "path"])
            }
            try db.create(table: "workspaceChat") { t in
                t.primaryKey("id", .text)
                t.column("projectID", .text).notNull().indexed().references("workspaceProject", onDelete: .restrict)
                t.column("localConversationID", .text).notNull().unique().references("conversation", onDelete: .restrict)
                t.column("title", .text).notNull()
                t.column("purpose", .text).notNull().defaults(to: "")
                t.column("kind", .text).notNull().check { $0 == "primary" || $0 == "temporary" }
                t.column("createdAt", .datetime).notNull()
                t.column("lastActivityAt", .datetime).notNull().indexed()
                t.column("archivedAt", .datetime)
            }
            try db.create(table: "workspaceProjectLink") { t in
                t.primaryKey("id", .text)
                t.column("projectID", .text).notNull().indexed().references("workspaceProject", onDelete: .restrict)
                t.column("provider", .text).notNull().check { $0 == "claude" || $0 == "codex" }
                t.column("externalID", .text).notNull()
                t.column("hostID", .text).notNull().defaults(to: "local")
                t.column("displayName", .text).notNull()
                t.column("sourceRoot", .text)
                t.uniqueKey(["provider", "hostID", "externalID"])
            }
            try db.create(table: "workspaceSessionLink") { t in
                t.primaryKey("id", .text)
                t.column("chatID", .text).notNull().indexed().references("workspaceChat", onDelete: .restrict)
                t.column("provider", .text).notNull().check { $0 == "claude" || $0 == "codex" || $0 == "local" }
                t.column("externalID", .text).notNull()
                t.column("hostID", .text).notNull().defaults(to: "local")
                t.column("displayName", .text).notNull()
                t.column("lastSyncedAt", .datetime)
                t.uniqueKey(["provider", "hostID", "externalID"])
            }
        }
        m.registerMigration("v18-native-history") { db in
            try db.create(table: "workspaceNativeSnapshot") { t in
                t.primaryKey("sessionLinkID", .text).references("workspaceSessionLink", onDelete: .restrict)
                t.column("directory", .text)
                t.column("parentExternalID", .text)
                t.column("providerUpdatedAt", .datetime)
                t.column("approvedAt", .datetime).notNull()
                t.column("lastSyncedAt", .datetime).notNull()
                t.column("coverage", .text).notNull()
                t.column("nextCursor", .text)
                t.column("direction", .text).notNull().check { $0 == "older" || $0 == "newer" }
            }
            try db.create(table: "workspaceNativeMessage") { t in
                t.primaryKey("id", .text)
                t.column("sessionLinkID", .text).notNull().indexed().references("workspaceSessionLink", onDelete: .restrict)
                t.column("externalID", .text).notNull()
                t.column("role", .text).notNull().check { $0 == "user" || $0 == "assistant" }
                t.column("text", .text).notNull()
                t.column("position", .integer).notNull()
                t.column("firstObservedAt", .datetime).notNull()
                t.column("lastObservedAt", .datetime).notNull()
                t.column("revision", .integer).notNull()
                t.uniqueKey(["sessionLinkID", "externalID"])
            }
            try db.create(table: "workspaceNativeRevision") { t in
                t.primaryKey("id", .text)
                t.column("messageID", .text).notNull().indexed().references("workspaceNativeMessage", onDelete: .restrict)
                t.column("revision", .integer).notNull()
                t.column("text", .text).notNull()
                t.column("observedAt", .datetime).notNull()
                t.uniqueKey(["messageID", "revision"])
            }
        }
        m.registerMigration("v19-native-history-refresh") { db in
            try db.alter(table: "workspaceNativeSnapshot") { t in
                // Existing lastSyncedAt values only prove that a page was read.
                t.add(column: "lastCompleteRefreshAt", .datetime)
                // Legacy parent IDs do not establish a fork/spawn relationship.
                t.add(column: "parentRelationship", .text)
            }
        }
        // Review ceilings and capture references only. No legacy row is
        // assigned, exported, indexed, or granted execution capabilities.
        m.registerMigration("v20-workspace-policy-capture-targets") { db in
            try db.create(table: "workspacePolicyState") { t in
                t.primaryKey("projectID", .text).references("workspaceProject", onDelete: .cascade)
                t.column("revision", .integer).notNull().defaults(to: 0).check { $0 >= 0 }
            }
            try db.execute(sql: "INSERT INTO workspacePolicyState(projectID, revision) SELECT id, 0 FROM workspaceProject")
            try db.create(table: "workspacePolicy") { t in
                t.primaryKey("projectID", .text).references("workspaceProject", onDelete: .cascade)
                t.column("revision", .integer).notNull().check { $0 > 0 }
                t.column("contextRevision", .integer).notNull().check { $0 >= 0 }
                t.column("reviewedAt", .datetime).notNull()
                t.column("allowedProvidersJSON", .text).notNull()
                t.column("foldersJSON", .text).notNull()
                t.column("instructions", .text).notNull()
            }
            try db.execute(sql: """
                CREATE TRIGGER workspacePolicyProjectInsert AFTER INSERT ON workspaceProject
                BEGIN INSERT INTO workspacePolicyState(projectID, revision) VALUES(NEW.id, 0); END;
                CREATE TRIGGER workspacePolicyInstructionsUpdate AFTER UPDATE OF instructions ON workspaceProject
                WHEN OLD.instructions IS NOT NEW.instructions
                BEGIN UPDATE workspacePolicyState SET revision = revision + 1 WHERE projectID = NEW.id; END;
                CREATE TRIGGER workspacePolicyFolderInsert AFTER INSERT ON workspaceFolder
                BEGIN UPDATE workspacePolicyState SET revision = revision + 1 WHERE projectID = NEW.projectID; END;
                CREATE TRIGGER workspacePolicyFolderDelete AFTER DELETE ON workspaceFolder
                BEGIN UPDATE workspacePolicyState SET revision = revision + 1 WHERE projectID = OLD.projectID; END;
                CREATE TRIGGER workspacePolicyFolderUpdate AFTER UPDATE OF id, projectID, path, access ON workspaceFolder
                WHEN OLD.id IS NOT NEW.id OR OLD.projectID IS NOT NEW.projectID OR OLD.path IS NOT NEW.path OR OLD.access IS NOT NEW.access
                BEGIN UPDATE workspacePolicyState SET revision = revision + 1 WHERE projectID IN (OLD.projectID, NEW.projectID); END;
                """)
            // Composite FK prevents a capture's project and chat disagreeing,
            // including direct writes. Existing chat identities remain stable.
            try db.create(index: "workspaceChatIdentityProject", on: "workspaceChat", columns: ["id", "projectID"], unique: true)
            try db.create(table: "workspaceCaptureTarget") { t in
                t.primaryKey("recordID", .text).references("captureRecord", onDelete: .cascade)
                t.column("projectID", .text).notNull().indexed().references("workspaceProject", onDelete: .restrict)
                t.column("chatID", .text).notNull().indexed()
                t.column("linkedAt", .datetime).notNull()
                t.foreignKey(["chatID", "projectID"], references: "workspaceChat", columns: ["id", "projectID"], onDelete: .restrict)
            }
            try db.execute(sql: """
                CREATE TRIGGER workspaceCaptureTargetImmutable BEFORE UPDATE ON workspaceCaptureTarget
                WHEN OLD.recordID IS NOT NEW.recordID OR OLD.chatID IS NOT NEW.chatID OR OLD.projectID IS NOT NEW.projectID
                BEGIN SELECT RAISE(ABORT, 'Workspace capture target is immutable'); END;
                """)
        }
        // Owned provider sessions are separate from local conversations and
        // imported evidence. No existing identity becomes controllable.
        m.registerMigration("v21-workspace-frontier-sessions") { db in
            try db.create(table: "workspaceFrontierContextState") { t in
                t.primaryKey("chatID", .text).references("workspaceChat", onDelete: .cascade)
                t.column("revision", .integer).notNull().defaults(to: 0)
            }
            try db.execute(sql: "INSERT INTO workspaceFrontierContextState(chatID, revision) SELECT id, 0 FROM workspaceChat")
            try db.execute(sql: """
                CREATE TRIGGER workspaceFrontierChatInsert AFTER INSERT ON workspaceChat
                BEGIN INSERT INTO workspaceFrontierContextState(chatID, revision) VALUES(NEW.id, 0); END;
                CREATE TRIGGER workspaceFrontierChatContextUpdate AFTER UPDATE OF title, purpose, archivedAt ON workspaceChat
                WHEN OLD.title IS NOT NEW.title OR OLD.purpose IS NOT NEW.purpose OR OLD.archivedAt IS NOT NEW.archivedAt
                BEGIN UPDATE workspaceFrontierContextState SET revision = revision + 1 WHERE chatID = NEW.id; END;
                CREATE TRIGGER workspaceFrontierProjectContextUpdate AFTER UPDATE OF title, isVisible, allowsCloud ON workspaceProject
                WHEN OLD.title IS NOT NEW.title OR OLD.isVisible IS NOT NEW.isVisible OR OLD.allowsCloud IS NOT NEW.allowsCloud
                BEGIN UPDATE workspaceFrontierContextState SET revision = revision + 1 WHERE chatID IN (SELECT id FROM workspaceChat WHERE projectID = NEW.id); END;
                """)
            try db.create(table: "workspaceFrontierSession") { t in
                t.primaryKey("id", .text)
                t.column("projectID", .text).notNull().references("workspaceProject", onDelete: .restrict)
                t.column("chatID", .text).notNull().indexed()
                t.foreignKey(["chatID", "projectID"], references: "workspaceChat", columns: ["id", "projectID"], onDelete: .restrict)
                t.column("provider", .text).notNull().check { $0 == "codex" }
                t.column("externalID", .text).unique()
                t.column("reviewedContext", .text).notNull()
                t.column("policyRevision", .integer).notNull()
                t.column("contextRevision", .integer).notNull()
                t.column("chatContextRevision", .integer).notNull()
                t.column("model", .text).notNull()
                t.column("effort", .text)
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull()
            }
            try db.create(table: "workspaceFrontierTurn") { t in
                t.primaryKey("id", .text)
                t.column("sessionID", .text).notNull().indexed().references("workspaceFrontierSession", onDelete: .restrict)
                t.column("state", .text).notNull().check { ["prepared", "running", "cancellationRequested", "completed", "failed", "cancelled", "outcomeUnknown", "interrupted"].contains($0) }
                t.column("promptText", .text).notNull()
                t.column("outputText", .text).notNull()
                t.column("providerTurnID", .text)
                t.column("inputTokens", .integer).check { $0 >= 0 }
                t.column("outputTokens", .integer).check { $0 >= 0 }
                t.column("startedAt", .datetime).notNull()
                t.column("endedAt", .datetime)
            }
            try db.execute(sql: """
                CREATE UNIQUE INDEX workspaceFrontierUnresolvedTurn ON workspaceFrontierTurn(sessionID)
                WHERE state NOT IN ('completed', 'failed', 'cancelled');
                CREATE TRIGGER workspaceFrontierSessionImmutable BEFORE UPDATE ON workspaceFrontierSession
                WHEN OLD.id IS NOT NEW.id OR OLD.projectID IS NOT NEW.projectID OR OLD.chatID IS NOT NEW.chatID
                  OR OLD.provider IS NOT NEW.provider OR (OLD.externalID IS NOT NULL AND OLD.externalID IS NOT NEW.externalID)
                  OR OLD.reviewedContext IS NOT NEW.reviewedContext OR OLD.policyRevision IS NOT NEW.policyRevision
                  OR OLD.contextRevision IS NOT NEW.contextRevision OR OLD.chatContextRevision IS NOT NEW.chatContextRevision
                  OR OLD.model IS NOT NEW.model OR OLD.effort IS NOT NEW.effort OR OLD.createdAt IS NOT NEW.createdAt
                BEGIN SELECT RAISE(ABORT, 'Owned frontier session identity and review are immutable'); END;
                CREATE TRIGGER workspaceFrontierImportedIdentity BEFORE UPDATE OF externalID ON workspaceFrontierSession
                WHEN NEW.externalID IS NOT NULL AND EXISTS (SELECT 1 FROM workspaceSessionLink
                    WHERE provider = 'codex' AND externalID = NEW.externalID)
                BEGIN SELECT RAISE(ABORT, 'Imported sessions cannot become owned sessions'); END;
                CREATE TRIGGER workspaceFrontierTurnImmutable BEFORE UPDATE ON workspaceFrontierTurn
                WHEN OLD.id IS NOT NEW.id OR OLD.sessionID IS NOT NEW.sessionID OR OLD.promptText IS NOT NEW.promptText
                  OR OLD.startedAt IS NOT NEW.startedAt OR (OLD.providerTurnID IS NOT NULL AND OLD.providerTurnID IS NOT NEW.providerTurnID)
                BEGIN SELECT RAISE(ABORT, 'Frontier turn identity and input are immutable'); END;
                """)
        }
        // Native relationships are intentionally separate from imported history,
        // isolated owned sessions and their folder/tool grants. No backfill.
        m.registerMigration("v22-workspace-codex-links") { db in
            try db.execute(sql: """
                CREATE TABLE workspaceCodexProjectLink (
                    id TEXT PRIMARY KEY NOT NULL,
                    projectID TEXT NOT NULL UNIQUE REFERENCES workspaceProject(id) ON DELETE RESTRICT,
                    hostID TEXT NOT NULL, profileNamespace TEXT NOT NULL, externalID TEXT NOT NULL,
                    approvedSnapshotJSON TEXT NOT NULL, observedSnapshotJSON TEXT NOT NULL,
                    approvedRootsJSON TEXT NOT NULL, observedRootsJSON TEXT NOT NULL,
                    state TEXT NOT NULL CHECK(state IN ('linked','conflict','reviewRequired')),
                    revision INTEGER NOT NULL CHECK(revision > 0),
                    createdAt DATETIME NOT NULL, updatedAt DATETIME NOT NULL,
                    UNIQUE(hostID, profileNamespace, externalID), UNIQUE(id, projectID, hostID, profileNamespace)
                );
                CREATE TABLE workspaceCodexChatLink (
                    id TEXT PRIMARY KEY NOT NULL,
                    projectLinkID TEXT NOT NULL,
                    projectID TEXT NOT NULL,
                    chatID TEXT NOT NULL UNIQUE,
                    hostID TEXT NOT NULL, profileNamespace TEXT NOT NULL, externalID TEXT NOT NULL,
                    workingDirectory TEXT NOT NULL,
                    revision INTEGER NOT NULL CHECK(revision > 0),
                    createdAt DATETIME NOT NULL,
                    FOREIGN KEY(projectLinkID, projectID, hostID, profileNamespace)
                        REFERENCES workspaceCodexProjectLink(id, projectID, hostID, profileNamespace) ON DELETE CASCADE,
                    FOREIGN KEY(chatID, projectID) REFERENCES workspaceChat(id, projectID) ON DELETE RESTRICT,
                    UNIQUE(hostID, profileNamespace, externalID)
                );
                CREATE TABLE workspaceCodexNativeAuthorization (
                    chatLinkID TEXT PRIMARY KEY NOT NULL REFERENCES workspaceCodexChatLink(id) ON DELETE CASCADE,
                    projectRevision INTEGER NOT NULL, chatRevision INTEGER NOT NULL,
                    mode TEXT NOT NULL CHECK(mode = 'nativeCodex'),
                    effectiveConfigurationFingerprint TEXT NOT NULL,
                    reviewedPolicySummary TEXT NOT NULL,
                    approvedAt DATETIME NOT NULL
                );
                CREATE TRIGGER workspaceCodexProjectIdentityImmutable BEFORE UPDATE ON workspaceCodexProjectLink
                WHEN OLD.id IS NOT NEW.id OR OLD.projectID IS NOT NEW.projectID OR OLD.hostID IS NOT NEW.hostID
                  OR OLD.profileNamespace IS NOT NEW.profileNamespace OR OLD.externalID IS NOT NEW.externalID
                  OR OLD.createdAt IS NOT NEW.createdAt
                BEGIN SELECT RAISE(ABORT, 'Native project relationship identity is immutable'); END;
                CREATE TRIGGER workspaceCodexChatIdentityImmutable BEFORE UPDATE ON workspaceCodexChatLink
                BEGIN SELECT RAISE(ABORT, 'Native chat relationship is immutable; unlink and review again'); END;
                CREATE TRIGGER workspaceCodexProjectHidden AFTER UPDATE OF isVisible ON workspaceProject
                WHEN OLD.isVisible IS NOT NEW.isVisible
                BEGIN DELETE FROM workspaceCodexNativeAuthorization WHERE chatLinkID IN
                    (SELECT id FROM workspaceCodexChatLink WHERE projectID = NEW.id); END;
                CREATE TRIGGER workspaceCodexChatArchived AFTER UPDATE OF archivedAt ON workspaceChat
                WHEN OLD.archivedAt IS NOT NEW.archivedAt
                BEGIN DELETE FROM workspaceCodexNativeAuthorization WHERE chatLinkID IN
                    (SELECT id FROM workspaceCodexChatLink WHERE chatID = NEW.id); END;
                """)
        }
        // The canonical native cache is not an import or an owned session. An
        // observation refresh replaces only this projection, never local turns.
        m.registerMigration("v23-workspace-codex-native") { db in
            try db.execute(sql: """
                CREATE TABLE workspaceCodexNativeProjection (
                    chatLinkID TEXT PRIMARY KEY NOT NULL REFERENCES workspaceCodexChatLink(id) ON DELETE CASCADE,
                    revision INTEGER NOT NULL CHECK(revision > 0),
                    snapshotJSON TEXT NOT NULL, observedAt DATETIME NOT NULL
                );
                CREATE TABLE workspaceCodexNativeObservation (
                    id TEXT PRIMARY KEY NOT NULL, chatLinkID TEXT NOT NULL,
                    hostID TEXT NOT NULL, profileNamespace TEXT NOT NULL, nativeThreadID TEXT NOT NULL,
                    projectionRevision INTEGER NOT NULL, snapshotJSON TEXT NOT NULL, observedAt DATETIME NOT NULL,
                    UNIQUE(chatLinkID, projectionRevision)
                );
                CREATE INDEX workspaceCodexNativeObservationLink ON workspaceCodexNativeObservation(chatLinkID, projectionRevision);
                CREATE TABLE workspaceCodexNativeItem (
                    chatLinkID TEXT NOT NULL REFERENCES workspaceCodexNativeProjection(chatLinkID) ON DELETE CASCADE,
                    nativeTurnID TEXT NOT NULL, nativeItemID TEXT NOT NULL,
                    turnOrder INTEGER NOT NULL CHECK(turnOrder >= 0), itemOrder INTEGER NOT NULL CHECK(itemOrder >= 0),
                    kind TEXT NOT NULL, role TEXT CHECK(role IN ('user','assistant')),
                    text TEXT NOT NULL, turnState TEXT NOT NULL, itemState TEXT NOT NULL,
                    rawJSON TEXT NOT NULL, timestamp DATETIME NOT NULL, firstObservedAt DATETIME NOT NULL,
                    PRIMARY KEY(chatLinkID, nativeTurnID, nativeItemID)
                );
                CREATE INDEX workspaceCodexNativeItemOrder ON workspaceCodexNativeItem(chatLinkID, turnOrder, itemOrder);
                CREATE TABLE workspaceCodexNativeOperation (
                    id TEXT PRIMARY KEY NOT NULL, chatLinkID TEXT NOT NULL,
                    projectID TEXT NOT NULL, chatID TEXT NOT NULL,
                    hostID TEXT NOT NULL, profileNamespace TEXT NOT NULL, nativeThreadID TEXT NOT NULL,
                    kind TEXT NOT NULL CHECK(kind IN ('send','rename','archive','restore','move')),
                    state TEXT NOT NULL CHECK(state IN ('requested','prepared','deliveryUnknown','acknowledged','completed','failed','interrupted','cancelled')),
                    projectRevision INTEGER NOT NULL, chatRevision INTEGER NOT NULL,
                    projectionRevision INTEGER NOT NULL,
                    effectiveConfigurationFingerprint TEXT, userMessage TEXT, requestedValue TEXT,
                    nativeTurnID TEXT, cancellationRequestedAt DATETIME, failureCode TEXT,
                    revision INTEGER NOT NULL CHECK(revision > 0),
                    createdAt DATETIME NOT NULL, updatedAt DATETIME NOT NULL, endedAt DATETIME
                );
                CREATE UNIQUE INDEX workspaceCodexNativeUnresolvedOperation ON workspaceCodexNativeOperation(chatLinkID)
                    WHERE state NOT IN ('completed','failed','interrupted','cancelled');
                CREATE UNIQUE INDEX workspaceCodexNativeUnresolvedIdentity ON workspaceCodexNativeOperation(hostID, profileNamespace, nativeThreadID)
                    WHERE state NOT IN ('completed','failed','interrupted','cancelled');
                CREATE TABLE workspaceCodexNativeOperationEvent (
                    operationID TEXT NOT NULL REFERENCES workspaceCodexNativeOperation(id) ON DELETE RESTRICT,
                    revision INTEGER NOT NULL, state TEXT NOT NULL, timestamp DATETIME NOT NULL,
                    PRIMARY KEY(operationID, revision)
                );
                CREATE TRIGGER workspaceCodexNativeOperationImmutable BEFORE UPDATE ON workspaceCodexNativeOperation
                WHEN OLD.id IS NOT NEW.id OR OLD.chatLinkID IS NOT NEW.chatLinkID
                  OR OLD.projectID IS NOT NEW.projectID OR OLD.chatID IS NOT NEW.chatID
                  OR OLD.hostID IS NOT NEW.hostID OR OLD.profileNamespace IS NOT NEW.profileNamespace
                  OR OLD.nativeThreadID IS NOT NEW.nativeThreadID OR OLD.kind IS NOT NEW.kind
                  OR OLD.projectRevision IS NOT NEW.projectRevision OR OLD.chatRevision IS NOT NEW.chatRevision
                  OR OLD.projectionRevision IS NOT NEW.projectionRevision
                  OR OLD.effectiveConfigurationFingerprint IS NOT NEW.effectiveConfigurationFingerprint
                  OR OLD.userMessage IS NOT NEW.userMessage OR OLD.requestedValue IS NOT NEW.requestedValue
                  OR OLD.createdAt IS NOT NEW.createdAt
                  OR (OLD.nativeTurnID IS NOT NULL AND OLD.nativeTurnID IS NOT NEW.nativeTurnID)
                  OR (OLD.cancellationRequestedAt IS NOT NULL AND OLD.cancellationRequestedAt IS NOT NEW.cancellationRequestedAt)
                BEGIN SELECT RAISE(ABORT, 'Native operation identity and delivery evidence are immutable'); END;
                """)
        }
        m.registerMigration("v24-frontier-turn-failure-reason") { db in
            // Why a turn failed, so a stopped or undelivered message can be
            // explained later. Additive; earlier turns keep a null reason.
            try db.alter(table: "workspaceFrontierTurn") { t in t.add(column: "failureReason", .text) }
        }
        m.registerMigration("v25-workspace-handover") { db in
            // D30: the exact chat history that travelled with an acknowledged
            // turn, and the watermark of what each provider thread has seen.
            try db.create(table: "workspaceHandover") { t in
                t.primaryKey("id", .text)
                t.column("chatID", .text).notNull().indexed().references("workspaceChat", onDelete: .restrict)
                t.column("threadKey", .text).notNull()
                t.column("turnID", .text).notNull()
                t.column("entryCount", .integer).notNull().check { $0 > 0 }
                t.column("omittedCount", .integer).notNull().check { $0 >= 0 }
                t.column("providers", .text).notNull()
                t.column("text", .text).notNull()
                t.column("throughTimestamp", .datetime).notNull()
                t.column("throughEntryID", .text).notNull()
                t.column("anchorTimestamp", .datetime).notNull()
                t.column("createdAt", .datetime).notNull()
                t.uniqueKey(["threadKey", "turnID"])
            }
            try db.create(index: "workspaceHandoverThread", on: "workspaceHandover", columns: ["threadKey", "throughTimestamp"])
        }
        // Additive Claude Code persistence. Existing Codex/native/local history
        // and handover evidence remain untouched; no imported ID is adopted.
        m.registerMigration("v26-workspace-claude-sessions") { db in
            try db.create(table: "workspaceClaudeSession") { t in
                t.primaryKey("id", .text)
                t.column("projectID", .text).notNull().references("workspaceProject", onDelete: .restrict)
                t.column("chatID", .text).notNull().indexed()
                t.foreignKey(["chatID", "projectID"], references: "workspaceChat", columns: ["id", "projectID"], onDelete: .restrict)
                t.column("profileNamespace", .text).notNull()
                t.column("externalID", .text)
                t.column("reviewedContext", .text).notNull()
                t.column("policyRevision", .integer).notNull()
                t.column("contextRevision", .integer).notNull()
                t.column("chatContextRevision", .integer).notNull()
                t.column("model", .text).notNull()
                t.column("effort", .text)
                t.column("createdAt", .datetime).notNull()
                t.column("updatedAt", .datetime).notNull()
                t.uniqueKey(["profileNamespace", "externalID"])
            }
            try db.create(table: "workspaceClaudeTurn") { t in
                t.primaryKey("id", .text)
                t.column("sessionID", .text).notNull().indexed().references("workspaceClaudeSession", onDelete: .restrict)
                t.column("state", .text).notNull().check { ["prepared", "running", "cancellationRequested", "completed", "failed", "cancelled", "outcomeUnknown", "interrupted"].contains($0) }
                t.column("promptText", .text).notNull()
                t.column("outputText", .text).notNull()
                t.column("providerTurnID", .text)
                t.column("inputTokens", .integer).check { $0 >= 0 }
                t.column("outputTokens", .integer).check { $0 >= 0 }
                t.column("startedAt", .datetime).notNull()
                t.column("endedAt", .datetime)
                t.column("failureReason", .text)
            }
            try db.execute(sql: """
                CREATE UNIQUE INDEX workspaceClaudeUnresolvedTurn ON workspaceClaudeTurn(sessionID)
                WHERE state NOT IN ('completed', 'failed', 'cancelled');
                CREATE TRIGGER workspaceClaudeSessionImmutable BEFORE UPDATE ON workspaceClaudeSession
                WHEN OLD.id IS NOT NEW.id OR OLD.projectID IS NOT NEW.projectID OR OLD.chatID IS NOT NEW.chatID
                  OR OLD.profileNamespace IS NOT NEW.profileNamespace OR (OLD.externalID IS NOT NULL AND OLD.externalID IS NOT NEW.externalID)
                  OR OLD.reviewedContext IS NOT NEW.reviewedContext OR OLD.policyRevision IS NOT NEW.policyRevision
                  OR OLD.contextRevision IS NOT NEW.contextRevision OR OLD.chatContextRevision IS NOT NEW.chatContextRevision
                  OR OLD.model IS NOT NEW.model OR OLD.effort IS NOT NEW.effort OR OLD.createdAt IS NOT NEW.createdAt
                BEGIN SELECT RAISE(ABORT, 'Owned Claude session identity and review are immutable'); END;
                CREATE TRIGGER workspaceClaudeImportedIdentity BEFORE UPDATE OF externalID ON workspaceClaudeSession
                WHEN NEW.externalID IS NOT NULL AND EXISTS (SELECT 1 FROM workspaceSessionLink
                    WHERE provider = 'claude' AND externalID = NEW.externalID)
                BEGIN SELECT RAISE(ABORT, 'Imported sessions cannot become owned sessions'); END;
                CREATE TRIGGER workspaceClaudeTurnImmutable BEFORE UPDATE ON workspaceClaudeTurn
                WHEN OLD.id IS NOT NEW.id OR OLD.sessionID IS NOT NEW.sessionID OR OLD.promptText IS NOT NEW.promptText
                  OR OLD.startedAt IS NOT NEW.startedAt OR (OLD.providerTurnID IS NOT NULL AND OLD.providerTurnID IS NOT NEW.providerTurnID)
                BEGIN SELECT RAISE(ABORT, 'Claude turn identity and input are immutable'); END;
                """)
        }
        m.registerMigration("v27-workspace-claude-owned-history") { db in
            try db.create(table: "workspaceClaudeMessageIdentity") { t in
                t.column("sessionID", .text).notNull().references("workspaceClaudeSession", onDelete: .restrict)
                t.column("externalID", .text).notNull()
                t.column("turnID", .text).notNull().indexed().references("workspaceClaudeTurn", onDelete: .restrict)
                t.column("role", .text).notNull().check { ["user", "assistant"].contains($0) }
                t.primaryKey(["sessionID", "externalID"])
            }
            try db.create(table: "workspaceClaudeHistoryObservation") { t in
                t.autoIncrementedPrimaryKey("id")
                t.column("sessionID", .text).notNull().indexed().references("workspaceClaudeSession", onDelete: .restrict)
                t.column("observedAt", .datetime).notNull()
                t.column("snapshotJSON", .text).notNull()
            }
            try db.execute(sql: """
                CREATE UNIQUE INDEX workspaceClaudeUserIdentity ON workspaceClaudeMessageIdentity(turnID) WHERE role = 'user';
                CREATE TRIGGER workspaceClaudeMessageIdentityImmutable BEFORE UPDATE ON workspaceClaudeMessageIdentity
                BEGIN SELECT RAISE(ABORT, 'Claude message attribution is immutable'); END;
                CREATE TRIGGER workspaceClaudeMessageIdentitySession BEFORE INSERT ON workspaceClaudeMessageIdentity
                WHEN NOT EXISTS (SELECT 1 FROM workspaceClaudeTurn WHERE id = NEW.turnID AND sessionID = NEW.sessionID)
                BEGIN SELECT RAISE(ABORT, 'Claude message attribution must belong to the turn session'); END;
                CREATE TRIGGER workspaceClaudeHistoryObservationImmutable BEFORE UPDATE ON workspaceClaudeHistoryObservation
                BEGIN SELECT RAISE(ABORT, 'Claude history observations are immutable'); END;
                """)
        }
        m.registerMigration("v28-agent-chat-journal") { db in
            try db.create(table: "agentChatSession") { t in
                t.primaryKey("id", .text)
                t.column("chatID", .text).notNull().references("workspaceChat", onDelete: .restrict)
                t.column("provider", .text).notNull()
                t.column("host", .text)
                t.column("profile", .text)
                t.column("nativeID", .text)
                t.column("cwd", .text).notNull()
                t.column("model", .text).notNull()
                t.column("effort", .text)
                t.column("mode", .text).notNull()
                t.uniqueKey(["chatID", "provider"])
                t.uniqueKey(["provider", "host", "profile", "nativeID"])
                t.uniqueKey(["id", "chatID", "provider"])
                t.check(sql: "(host IS NULL AND profile IS NULL AND nativeID IS NULL) OR (host IS NOT NULL AND profile IS NOT NULL AND nativeID IS NOT NULL)")
            }
            try db.create(table: "agentTranscriptEntry") { t in
                t.primaryKey("id", .text)
                t.column("chatID", .text).notNull().references("workspaceChat", onDelete: .restrict)
                t.column("provider", .text).notNull()
                t.column("kind", .text).notNull()
                t.column("text", .text).notNull()
                t.column("payloadJSON", .text)
                t.column("sessionID", .text)
                t.column("nativeMessageID", .text)
                t.column("position", .integer).notNull().check { $0 >= 0 }
                t.uniqueKey(["chatID", "position"])
                t.uniqueKey(["sessionID", "nativeMessageID"])
                t.foreignKey(["sessionID", "chatID", "provider"], references: "agentChatSession", columns: ["id", "chatID", "provider"], onDelete: .restrict)
                t.check(sql: "nativeMessageID IS NULL OR sessionID IS NOT NULL")
            }
            try db.create(table: "agentTurn") { t in
                t.primaryKey("id", .text)
                t.column("chatID", .text).notNull().references("workspaceChat", onDelete: .restrict)
                t.column("sessionID", .text).notNull().references("agentChatSession", onDelete: .restrict)
                t.column("prompt", .text).notNull()
                t.column("delivery", .text).notNull().check { ["prepared", "deliveryUnknown", "acknowledged"].contains($0) }
                t.column("state", .text).notNull().check { ["running", "completed", "interrupted", "failed"].contains($0) }
                t.column("resendCount", .integer).notNull().check { (0...1).contains($0) }
                t.column("partialOutput", .text).notNull()
                t.column("startedAt", .datetime).notNull()
                t.column("endedAt", .datetime)
            }
            try db.execute(sql: """
                CREATE UNIQUE INDEX agentRunningTurn ON agentTurn(chatID) WHERE state = 'running';
                CREATE TRIGGER agentTurnChat BEFORE INSERT ON agentTurn
                WHEN NOT EXISTS (SELECT 1 FROM agentChatSession WHERE id = NEW.sessionID AND chatID = NEW.chatID)
                BEGIN SELECT RAISE(ABORT, 'Turn must belong to its chat session'); END;
                """)
        }
        m.registerMigration("v29-agent-handover") { db in
            try db.alter(table: "agentChatSession") { t in
                t.add(column: "instructions", .text).notNull().defaults(to: "")
            }
            try db.create(table: "agentHandover") { t in
                t.primaryKey("turnID", .text).references("agentTurn", onDelete: .restrict)
                t.column("contextJSON", .text).notNull()
            }
        }
        m.registerMigration("v30-agent-followup-inputs") { db in
            try db.alter(table: "agentTurn") { t in
                t.add(column: "parentInputID", .text).references("agentTurn", onDelete: .restrict)
            }
            try db.execute(sql: """
                DROP INDEX agentRunningTurn;
                CREATE UNIQUE INDEX agentRunningTurn ON agentTurn(chatID)
                    WHERE state = 'running' AND parentInputID IS NULL;
                CREATE TRIGGER agentFollowupScope BEFORE INSERT ON agentTurn
                WHEN NEW.parentInputID IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM agentTurn WHERE id = NEW.parentInputID
                        AND chatID = NEW.chatID AND sessionID = NEW.sessionID AND state = 'running')
                BEGIN SELECT RAISE(ABORT, 'Follow-up must belong to an active input'); END;
                CREATE TRIGGER agentRootTurnExclusive BEFORE INSERT ON agentTurn
                WHEN NEW.parentInputID IS NULL AND EXISTS (
                    SELECT 1 FROM agentTurn WHERE chatID = NEW.chatID AND state = 'running')
                BEGIN SELECT RAISE(ABORT, 'Chat already has an active input'); END;
                """)
        }
        m.registerMigration("v31-agent-worktrees") { db in
            try db.alter(table: "agentChatSession") { t in
                t.add(column: "additionalRootsJSON", .text).notNull().defaults(to: "[]")
            }
            try db.create(table: "agentWorktree") { t in
                t.primaryKey("chatID", .text).references("workspaceChat", onDelete: .restrict)
                t.column("projectID", .text).notNull().references("workspaceProject", onDelete: .restrict)
                t.column("repositoryPath", .text).notNull()
                t.column("worktreePath", .text).notNull().unique()
                t.column("cwdPath", .text).notNull()
                t.column("branch", .text).notNull()
                t.column("additionalRootsJSON", .text).notNull()
                t.column("state", .text).notNull().check { ["creating", "ready", "failed"].contains($0) }
            }
            try db.execute(sql: """
                CREATE TRIGGER agentWorktreeIdentity BEFORE UPDATE ON agentWorktree
                WHEN OLD.chatID IS NOT NEW.chatID OR OLD.projectID IS NOT NEW.projectID
                  OR OLD.repositoryPath IS NOT NEW.repositoryPath OR OLD.worktreePath IS NOT NEW.worktreePath
                  OR OLD.cwdPath IS NOT NEW.cwdPath OR OLD.branch IS NOT NEW.branch OR OLD.additionalRootsJSON IS NOT NEW.additionalRootsJSON
                  OR OLD.state != 'creating' OR NEW.state = 'creating'
                BEGIN SELECT RAISE(ABORT, 'Worktree ownership is immutable'); END;
                """)
        }
        m.registerMigration("v32-agent-history-reconciliation") { db in
            try db.alter(table: "agentTranscriptEntry") { t in
                t.add(column: "isActive", .boolean).notNull().defaults(to: true)
            }
            // Immutable observations preserve replaced/deleted native evidence.
            try db.create(table: "agentHistoryObservation") { t in
                t.autoIncrementedPrimaryKey("id")
                t.column("sessionID", .text).notNull().references("agentChatSession", onDelete: .restrict)
                t.column("identityJSON", .text).notNull()
                t.column("snapshotJSON", .text).notNull()
            }
        }
        m.registerMigration("v33-workspace-agent-setup") { db in
            try db.create(table: "workspaceAgentSetup") { t in
                t.primaryKey("projectID", .text).references("workspaceProject", onDelete: .cascade)
                t.column("approvedProjectServers", .text).notNull().defaults(to: "[]")
                t.column("deniedProjectServers", .text).notNull().defaults(to: "[]")
                t.column("approvedProjectServerFingerprints", .text).notNull().defaults(to: "{}")
                t.column("extraServersJSON", .text).notNull().defaults(to: "{}")
                t.column("disabledGlobalServers", .text).notNull().defaults(to: "[]")
                t.column("alwaysAllowedTools", .text).notNull().defaults(to: "[]")
                t.column("permissionSource", .text).notNull().defaults(to: "repo")
                    .check { ["repo", "aitvaras"].contains($0) }
                t.column("localMayUseMCP", .boolean).notNull().defaults(to: false)
            }
        }
        m.registerMigration("v34-agent-conversation-forks") { db in
            try db.alter(table: "agentChatSession") { t in
                t.add(column: "forkOrigin", .text)
            }
        }
        m.registerMigration("v35-claude-provider-profiles") { db in
            try db.create(table: "agentProviderProfile") { t in
                t.primaryKey("id", .text)
                t.column("name", .text).notNull()
                t.column("kind", .text).notNull().check { $0 == "claude" }
                t.column("badge", .text).notNull()
                t.column("colour", .text).notNull()
                t.column("defaultModel", .text).notNull()
                t.column("defaultEffort", .text).notNull()
                t.column("configDirectory", .text)
                t.column("sortOrder", .integer).notNull()
                t.column("createdAt", .datetime).notNull()
                t.column("isDeleted", .boolean).notNull().defaults(to: false)
            }
            try AgentProviderProfile(id: AgentProviderProfile.defaultClaudeID, name: "Claude").insert(db)
            // SQLite cannot drop a table-level UNIQUE constraint. Rebuild while
            // GRDB defers foreign-key checking; IDs and all referenced rows stay.
            try db.execute(sql: """
                CREATE TABLE agentChatSession_profiles (
                    id TEXT PRIMARY KEY NOT NULL,
                    chatID TEXT NOT NULL REFERENCES workspaceChat(id) ON DELETE RESTRICT,
                    provider TEXT NOT NULL, host TEXT, profile TEXT, nativeID TEXT,
                    cwd TEXT NOT NULL, model TEXT NOT NULL, effort TEXT, mode TEXT NOT NULL,
                    instructions TEXT NOT NULL DEFAULT '', additionalRootsJSON TEXT NOT NULL DEFAULT '[]', forkOrigin TEXT,
                    providerProfile TEXT NOT NULL DEFAULT 'default',
                    UNIQUE(chatID, provider, providerProfile), UNIQUE(provider, host, profile, nativeID),
                    UNIQUE(id, chatID, provider),
                    CHECK ((host IS NULL AND profile IS NULL AND nativeID IS NULL) OR
                           (host IS NOT NULL AND profile IS NOT NULL AND nativeID IS NOT NULL))
                );
                INSERT INTO agentChatSession_profiles
                    (id, chatID, provider, host, profile, nativeID, cwd, model, effort, mode, instructions, additionalRootsJSON, forkOrigin)
                    SELECT id, chatID, provider, host, profile, nativeID, cwd, model, effort, mode, instructions, additionalRootsJSON, forkOrigin FROM agentChatSession;
                DROP TRIGGER agentTurnChat;
                DROP TABLE agentChatSession;
                ALTER TABLE agentChatSession_profiles RENAME TO agentChatSession;
                CREATE TRIGGER agentTurnChat BEFORE INSERT ON agentTurn
                WHEN NOT EXISTS (SELECT 1 FROM agentChatSession WHERE id = NEW.sessionID AND chatID = NEW.chatID)
                BEGIN SELECT RAISE(ABORT, 'Turn must belong to its chat session'); END;
                """)
        }
        m.registerMigration("v36-home-attention") { db in
            try db.alter(table: "activityRun") { t in
                t.add(column: "jobKey", .text)
                t.add(column: "occurrenceCount", .integer).notNull().defaults(to: 1)
            }
            try db.create(index: "activityRunJobSuccess", on: "activityRun",
                          columns: ["jobKey", "state", "startedAt"])
            try db.alter(table: "heldNotification") { t in
                t.add(column: "dismissedAt", .datetime)
            }
        }
        m.registerMigration("v37-agent-pull-request") { db in
            try db.create(table: "agentPullRequest") { t in
                t.primaryKey("chatID", .text).references("workspaceChat", onDelete: .cascade)
                t.column("forge", .text).notNull()
                t.column("host", .text).notNull()
                t.column("repo", .text).notNull()
                t.column("number", .integer).notNull().check { $0 > 0 }
                t.column("url", .text).notNull()
                t.column("watch", .boolean).notNull().defaults(to: false)
                t.column("createdAt", .datetime).notNull()
                t.column("commentWatermark", .text)
                t.column("checkWatermark", .text)
            }
        }
        m.registerMigration("v38-agent-autonomous-turns") { db in
            // Rebuild to make prompt nullable; retain IDs, references and guards.
            try db.execute(sql: """
                CREATE TABLE agentTurn_origin (
                    id TEXT PRIMARY KEY NOT NULL,
                    chatID TEXT NOT NULL REFERENCES workspaceChat(id) ON DELETE RESTRICT,
                    sessionID TEXT NOT NULL REFERENCES agentChatSession(id) ON DELETE RESTRICT,
                    prompt TEXT,
                    origin TEXT NOT NULL DEFAULT 'user',
                    delivery TEXT NOT NULL CHECK(delivery IN ('prepared','deliveryUnknown','acknowledged')),
                    state TEXT NOT NULL CHECK(state IN ('running','completed','interrupted','failed')),
                    resendCount INTEGER NOT NULL CHECK(resendCount BETWEEN 0 AND 1),
                    partialOutput TEXT NOT NULL, startedAt DATETIME NOT NULL, endedAt DATETIME,
                    parentInputID TEXT REFERENCES agentTurn(id) ON DELETE RESTRICT,
                    CHECK ((origin = 'user' AND prompt IS NOT NULL) OR
                        (origin IN ('autonomous:wakeup','autonomous:backgroundTask','autonomous:monitor',
                            'autonomous:scheduled','autonomous:unknown') AND prompt IS NULL))
                );
                INSERT INTO agentTurn_origin
                    (id,chatID,sessionID,prompt,delivery,state,resendCount,partialOutput,startedAt,endedAt,parentInputID)
                    SELECT id,chatID,sessionID,prompt,delivery,state,resendCount,partialOutput,startedAt,endedAt,parentInputID FROM agentTurn;
                DROP TABLE agentTurn;
                ALTER TABLE agentTurn_origin RENAME TO agentTurn;
                CREATE UNIQUE INDEX agentRunningTurn ON agentTurn(chatID)
                    WHERE state = 'running' AND parentInputID IS NULL;
                CREATE TRIGGER agentTurnChat BEFORE INSERT ON agentTurn
                WHEN NOT EXISTS (SELECT 1 FROM agentChatSession WHERE id = NEW.sessionID AND chatID = NEW.chatID)
                BEGIN SELECT RAISE(ABORT, 'Turn must belong to its chat session'); END;
                CREATE TRIGGER agentFollowupScope BEFORE INSERT ON agentTurn
                WHEN NEW.parentInputID IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM agentTurn WHERE id = NEW.parentInputID
                        AND chatID = NEW.chatID AND sessionID = NEW.sessionID AND state = 'running')
                BEGIN SELECT RAISE(ABORT, 'Follow-up must belong to an active input'); END;
                CREATE TRIGGER agentRootTurnExclusive BEFORE INSERT ON agentTurn
                WHEN NEW.parentInputID IS NULL AND EXISTS (
                    SELECT 1 FROM agentTurn WHERE chatID = NEW.chatID AND state = 'running')
                BEGIN SELECT RAISE(ABORT, 'Chat already has an active input'); END;
                """)
        }
        m.registerMigration("v39-repair-claude-user-identities") { db in
            try Self.repairClaudeUserIdentities(in: db)
        }
        m.registerMigration("v40-agent-pending-wake") { db in
            try db.create(table: "agentPendingWake") { t in
                t.primaryKey("id", .text)
                t.column("chatID", .text).notNull().references("workspaceChat", onDelete: .cascade)
                t.column("sessionID", .text).notNull().references("agentChatSession", onDelete: .cascade)
                t.column("kind", .text).notNull()
                t.column("fireAt", .datetime)
                t.column("cronSpec", .text)
                t.column("prompt", .text)
                t.column("nativeToolID", .text).notNull()
                t.column("createdAt", .datetime).notNull()
                t.column("claimedAt", .datetime)
                t.column("firedAt", .datetime)
                t.column("claimedTurnID", .text)
                t.column("transportID", .text)
                t.column("recurring", .boolean).notNull().defaults(to: true)
                t.uniqueKey(["sessionID", "nativeToolID"])
            }
            try db.alter(table: "agentTurn") { t in t.add(column: "autonomousPrompt", .text) }
            try db.execute(sql: """
                CREATE TRIGGER agentWakeArchived AFTER UPDATE OF archivedAt ON workspaceChat
                WHEN NEW.archivedAt IS NOT NULL
                BEGIN DELETE FROM agentPendingWake WHERE chatID = NEW.id; END;
                """)
        }
        m.registerMigration("v41-agent-pull-request-origin") { db in
            // v38 enumerated autonomous reasons in a table-level CHECK.
            // Rebuild with the additional reason and retain the v40 prompt,
            // follow-up links, handover references and turn guards.
            try db.execute(sql: """
                CREATE TABLE agentTurn_new (
                    id TEXT PRIMARY KEY NOT NULL,
                    chatID TEXT NOT NULL REFERENCES workspaceChat(id) ON DELETE RESTRICT,
                    sessionID TEXT NOT NULL REFERENCES agentChatSession(id) ON DELETE RESTRICT,
                    prompt TEXT,
                    origin TEXT NOT NULL DEFAULT 'user',
                    delivery TEXT NOT NULL CHECK(delivery IN ('prepared','deliveryUnknown','acknowledged')),
                    state TEXT NOT NULL CHECK(state IN ('running','completed','interrupted','failed')),
                    resendCount INTEGER NOT NULL CHECK(resendCount BETWEEN 0 AND 1),
                    partialOutput TEXT NOT NULL, startedAt DATETIME NOT NULL, endedAt DATETIME,
                    parentInputID TEXT REFERENCES agentTurn(id) ON DELETE RESTRICT,
                    autonomousPrompt TEXT,
                    CHECK ((origin = 'user' AND prompt IS NOT NULL) OR
                        (origin IN ('autonomous:wakeup','autonomous:backgroundTask','autonomous:monitor',
                            'autonomous:scheduled','autonomous:unknown','autonomous:pullRequest') AND prompt IS NULL))
                );
                INSERT INTO agentTurn_new
                    (id,chatID,sessionID,prompt,origin,delivery,state,resendCount,partialOutput,startedAt,endedAt,parentInputID,autonomousPrompt)
                    SELECT id,chatID,sessionID,prompt,origin,delivery,state,resendCount,partialOutput,startedAt,endedAt,parentInputID,autonomousPrompt FROM agentTurn;
                DROP TABLE agentTurn;
                ALTER TABLE agentTurn_new RENAME TO agentTurn;
                CREATE UNIQUE INDEX agentRunningTurn ON agentTurn(chatID)
                    WHERE state = 'running' AND parentInputID IS NULL;
                CREATE TRIGGER agentTurnChat BEFORE INSERT ON agentTurn
                WHEN NOT EXISTS (SELECT 1 FROM agentChatSession WHERE id = NEW.sessionID AND chatID = NEW.chatID)
                BEGIN SELECT RAISE(ABORT, 'Turn must belong to its chat session'); END;
                CREATE TRIGGER agentFollowupScope BEFORE INSERT ON agentTurn
                WHEN NEW.parentInputID IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM agentTurn WHERE id = NEW.parentInputID
                        AND chatID = NEW.chatID AND sessionID = NEW.sessionID AND state = 'running')
                BEGIN SELECT RAISE(ABORT, 'Follow-up must belong to an active input'); END;
                CREATE TRIGGER agentRootTurnExclusive BEFORE INSERT ON agentTurn
                WHEN NEW.parentInputID IS NULL AND EXISTS (
                    SELECT 1 FROM agentTurn WHERE chatID = NEW.chatID AND state = 'running')
                BEGIN SELECT RAISE(ABORT, 'Chat already has an active input'); END;
                """)
        }
        m.registerMigration("v42-agent-auto-continue") { db in
            try db.create(table: "agentAutoContinue") { t in
                t.primaryKey("id", .text)
                t.column("chatID", .text).notNull().references("workspaceChat", onDelete: .restrict)
                t.column("failedInputID", .text).notNull().unique().references("agentTurn", onDelete: .restrict)
                t.column("sessionID", .text).notNull().references("agentChatSession", onDelete: .restrict)
                t.column("native", .text).notNull()
                t.column("scope", .text).notNull()
                t.column("createdAt", .datetime).notNull()
                t.column("inputRevision", .integer).notNull().check { $0 >= 0 }
                t.column("enabled", .boolean).notNull()
                t.column("keepAwake", .boolean).notNull()
                t.column("state", .text).notNull().check { ["pending", "claimed", "fired", "cancelled", "expired"].contains($0) }
                t.column("version", .integer).notNull().check { $0 >= 0 }
                t.column("windowID", .text)
                t.column("resetsAt", .datetime)
                t.column("resetSource", .text).notNull().check { ["request", "cached", "poll", "fallback"].contains($0) }
                t.column("nextCheckAt", .datetime).notNull()
                t.column("nextPollAt", .datetime)
                t.column("fallbackStartedAt", .datetime).notNull()
                t.column("retryCount", .integer).notNull().check { $0 >= 0 }
                t.column("continuationInputID", .text).unique()
                t.column("delivery", .text).notNull().check { ["prepared", "deliveryUnknown", "acknowledged"].contains($0) }
                t.column("lastActivityID", .text).references("activityEvent", onDelete: .restrict)
                t.column("updatedAt", .datetime).notNull()
            }
            try db.execute(sql: """
                CREATE UNIQUE INDEX agentAutoContinueActiveChat ON agentAutoContinue(chatID)
                WHERE state IN ('pending', 'claimed');
                """)
            try db.create(table: "agentChatInputRevision") { t in
                t.primaryKey("chatID", .text).references("workspaceChat", onDelete: .restrict)
                t.column("revision", .integer).notNull().check { $0 >= 0 }
            }
            try db.create(table: "agentUsageResetObservation") { t in
                t.primaryKey("id", .text)
                t.column("provider", .text).notNull().check { ["claude", "codex"].contains($0) }
                t.column("providerProfile", .text).notNull()
                t.column("accountKey", .text).notNull()
                t.column("windowID", .text).notNull()
                t.column("resetsAt", .datetime).notNull()
                t.column("observedAt", .datetime).notNull()
                t.uniqueKey(["provider", "providerProfile", "accountKey", "windowID"])
            }
        }
        m.registerMigration("v43-agent-automatic-input-receipts") { db in
            try db.create(table: "agentAutomaticInput") { t in
                t.primaryKey("id", .text).references("agentTurn", onDelete: .restrict)
                t.column("intentID", .text).notNull().references("agentAutoContinue", onDelete: .restrict)
                t.column("sessionID", .text).notNull().references("agentChatSession", onDelete: .restrict)
                t.column("native", .text).notNull()
                t.column("nativeMessageID", .text)
                t.column("nativeTurnID", .text)
                t.uniqueKey(["sessionID", "nativeMessageID"])
            }
        }
        m.registerMigration("v44-agent-account-keys") { db in
            let intents = try Row.fetchAll(db, sql: """
                SELECT id, scope FROM agentAutoContinue WHERE json_type(scope, '$.accountID') IS NOT NULL
                """)
            for row in intents {
                let scope: String = row["scope"]
                let id: UUID = row["id"]
                guard case .object(var fields)? = JSONValue.parse(scope) else { continue }
                let raw = fields.removeValue(forKey: "accountID")?.stringValue
                if let provider = fields["provider"]?.stringValue.flatMap(AgentProvider.init(rawValue:)),
                   let profile = fields["providerProfile"]?.stringValue,
                   let key = AgentUsageLimitScope.deriveAccountKey(provider: provider, profile: profile, accountID: raw) {
                    fields["accountKey"] = .string(key)
                }
                try db.execute(sql: "UPDATE agentAutoContinue SET scope = ? WHERE id = ?",
                               arguments: [JSONValue.object(fields).jsonString, id])
            }
            let stops = try Row.fetchAll(db, sql: """
                SELECT id, payloadJSON FROM agentTranscriptEntry WHERE kind = 'stopped' AND
                    json_type(CASE WHEN json_valid(payloadJSON) THEN payloadJSON END, '$.quotaContext.accountID') IS NOT NULL
                """)
            for row in stops {
                let payload: String = row["payloadJSON"]
                let id: UUID = row["id"]
                guard case .object(var fields)? = JSONValue.parse(payload),
                      case .object(var context)? = fields["quotaContext"] else { continue }
                let raw = context.removeValue(forKey: "accountID")?.stringValue
                if let provider = fields["provider"]?.stringValue.flatMap(AgentProvider.init(rawValue:)),
                   let profile = fields["providerProfile"]?.stringValue,
                   let key = AgentUsageLimitScope.deriveAccountKey(provider: provider, profile: profile, accountID: raw) {
                    context["accountKey"] = .string(key)
                }
                fields["quotaContext"] = .object(context)
                try db.execute(sql: "UPDATE agentTranscriptEntry SET payloadJSON = ? WHERE id = ?",
                               arguments: [JSONValue.object(fields).jsonString, id])
            }
            // Rate limit observations are disposable. New observations require a known key.
            try db.execute(sql: "DELETE FROM agentUsageResetObservation")
        }
        m.registerMigration("v45-gateway-upstream-accounts") { db in
            try db.create(table: "gatewayUpstreamAccount") { t in
                t.primaryKey("id", .blob)
                t.column("serverName", .text).notNull().indexed()
                t.column("definitionProjectID", .blob).references("workspaceProject", onDelete: .cascade)
                t.column("definitionFingerprint", .text).notNull()
                t.column("globallyAvailable", .boolean).notNull()
                t.column("isGlobalDefault", .boolean).notNull()
            }
            try db.create(index: "gatewayUpstreamGlobalDefault", on: "gatewayUpstreamAccount",
                          columns: ["serverName"], unique: true, condition: Column("isGlobalDefault") == true)
            try db.create(table: "gatewayProjectUpstreamSelection") { t in
                t.column("projectID", .blob).notNull().references("workspaceProject", onDelete: .cascade)
                t.column("serverName", .text).notNull()
                t.column("accountID", .blob).notNull().references("gatewayUpstreamAccount").indexed()
                t.primaryKey(["projectID", "serverName"])
            }
        }
        m.registerMigration("v46-gateway-tool-scopes") { db in
            try db.create(table: "gatewayProjectToolScopes") { t in
                t.primaryKey("projectID", .blob).references("workspaceProject", onDelete: .cascade)
                t.column("revision", .integer).notNull()
                t.column("scopesJSON", .text).notNull()
            }
        }
        m.registerMigration("v47-gateway-project-links") { db in
            try db.create(table: "gatewayProjectKnowledgeSource") { t in
                t.column("projectID", .blob).notNull().references("workspaceProject", onDelete: .cascade)
                t.column("sourceID", .text).notNull().indexed()
                t.primaryKey(["projectID", "sourceID"])
            }
            try db.create(table: "gatewayActivityProject") { t in
                t.primaryKey("eventID", .blob).references("activityEvent", onDelete: .cascade)
                t.column("projectID", .blob).notNull().indexed().references("workspaceProject", onDelete: .cascade)
            }
        }
        m.registerMigration("v48-gateway-account-trust") { db in
            try db.alter(table: "gatewayUpstreamAccount") { t in
                t.add(column: "trusted", .boolean).notNull().defaults(to: false)
                t.add(column: "label", .text)
            }
        }
        m.registerMigration("v49-gateway-account-authentication") { db in
            try db.alter(table: "gatewayUpstreamAccount") { t in
                t.add(column: "authKind", .text).notNull().defaults(to: "oauth")
                t.add(column: "headerName", .text)
            }
        }
        m.registerMigration("v50-chat-tool-permissions") { db in
            try db.create(table: "agentChatPermissions") { t in
                t.primaryKey("chatID", .blob).references("workspaceChat", onDelete: .cascade)
                t.column("policy", .text).notNull()
            }
        }
        m.registerMigration("v51-gateway-project-tool-grants") { db in
            try db.create(table: "gatewayProjectToolGrant") { t in
                t.column("projectID", .blob).notNull().references("workspaceProject", onDelete: .cascade)
                t.column("toolRevision", .text).notNull()
                t.primaryKey(["projectID", "toolRevision"])
            }
        }
        m.registerMigration("v52-project-chat-permissions") { db in
            try db.create(table: "agentProjectChatPermissions") { t in
                t.primaryKey("projectID", .blob).references("workspaceProject", onDelete: .cascade)
                t.column("policy", .text).notNull()
            }
            // Older selections lack timestamps. Seed only where saved chats agree.
            try db.execute(sql: """
                INSERT INTO agentProjectChatPermissions (projectID, policy)
                SELECT chat.projectID, MIN(p.policy)
                FROM agentChatPermissions p JOIN workspaceChat chat ON chat.id = p.chatID
                GROUP BY chat.projectID
                HAVING COUNT(DISTINCT json_array(json_extract(p.policy, '$.commands'),
                    json_extract(p.policy, '$.mcp'), json_extract(p.policy, '$.isPlan'))) = 1
                """)
        }
        m.registerMigration("v53-gateway-server-approval") { db in
            try db.alter(table: "gatewayUpstreamAccount") { t in
                t.add(column: "approvalDefaultsToAsk", .boolean).notNull().defaults(to: false)
            }
            try db.alter(table: "gatewayProjectToolGrant") { t in
                t.add(column: "accountID", .blob).references("gatewayUpstreamAccount", onDelete: .cascade)
                t.add(column: "toolName", .text)
            }
            try db.create(table: "gatewayProjectServerApproval") { t in
                t.column("projectID", .blob).notNull().references("workspaceProject", onDelete: .cascade)
                t.column("accountID", .blob).notNull().references("gatewayUpstreamAccount", onDelete: .cascade)
                t.column("mode", .text).notNull()
                t.primaryKey(["projectID", "accountID"])
            }
            try db.create(table: "gatewayProjectToolOverride") { t in
                t.column("projectID", .blob).notNull().references("workspaceProject", onDelete: .cascade)
                t.column("accountID", .blob).notNull().references("gatewayUpstreamAccount", onDelete: .cascade)
                t.column("toolRevision", .text).notNull()
                t.column("toolName", .text).notNull()
                t.column("risk", .text).notNull()
                t.primaryKey(["projectID", "toolRevision"])
            }
        }
        m.registerMigration("v54-agent-message-queue") { db in
            try db.create(table: "agentMessageQueue") { t in
                t.column("chatID", .blob).notNull().primaryKey().references("workspaceChat", onDelete: .cascade)
                t.column("payload", .blob).notNull()
            }
        }
        m.registerMigration("v55-configured-providers") { db in
            try db.execute(sql: """
                ALTER TABLE agentProviderProfile RENAME TO agentProviderProfile_legacy;
                CREATE TABLE agentProviderProfile (
                    id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL,
                    kind TEXT NOT NULL CHECK(kind IN ('claude', 'codex', 'local')),
                    badge TEXT NOT NULL, colour TEXT NOT NULL, defaultModel TEXT NOT NULL,
                    defaultEffort TEXT NOT NULL, configDirectory TEXT, sortOrder INTEGER NOT NULL,
                    createdAt DATETIME NOT NULL, isDeleted BOOLEAN NOT NULL DEFAULT 0
                );
                INSERT INTO agentProviderProfile SELECT * FROM agentProviderProfile_legacy;
                DROP TABLE agentProviderProfile_legacy;
                """)
            func usedDefault(_ provider: AgentProvider) throws -> Bool {
                try Bool.fetchOne(db, sql: """
                    SELECT EXISTS(
                        SELECT 1 FROM agentChatSession WHERE provider = :provider AND providerProfile = 'default'
                        UNION ALL SELECT 1 FROM kv AS selection WHERE selection.value = :provider AND (
                            (selection.key = 'agent.lastProvider' AND NOT EXISTS (
                                SELECT 1 FROM kv WHERE key = 'agent.lastProfile' AND value LIKE :customChoice
                            )) OR (selection.key LIKE 'agent.provider.%' AND NOT EXISTS (
                                SELECT 1 FROM kv WHERE key = :profileKey || substr(selection.key, length('agent.provider.') + 1)
                                    AND value NOT IN ('default', '')
                            ))
                        )
                    )
                    """, arguments: ["provider": provider.rawValue, "customChoice": provider.rawValue + ":%",
                                     "profileKey": "agent." + provider.rawValue + "Profile."]) == true
            }
            if var claude = try AgentProviderProfile.fetchOne(db, key: AgentProviderProfile.defaultClaudeID),
               claude.name == "Claude", claude.badge == "C", claude.colour == "orange",
               claude.defaultModel == "opus", claude.defaultEffort == "medium", try !usedDefault(.claude) {
                claude.isDeleted = true
                try claude.update(db)
            }
            var order = (try Int.fetchOne(db, sql: "SELECT MAX(sortOrder) FROM agentProviderProfile") ?? -1) + 1
            for (provider, name, badge, colour) in [(AgentProvider.codex, "Codex", "C", "blue"),
                                                   (.local, "Local", "L", "green")] {
                if try usedDefault(provider) {
                    try AgentProviderProfile(id: AgentProviderProfile.defaultID(for: provider), name: name,
                        kind: provider, badge: badge, colour: colour, sortOrder: order).insert(db)
                    order += 1
                }
            }
        }
        m.registerMigration("v56-copilot-provider-profile") { db in
            try db.execute(sql: """
                ALTER TABLE agentProviderProfile RENAME TO agentProviderProfile_legacy;
                CREATE TABLE agentProviderProfile (
                    id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL,
                    kind TEXT NOT NULL CHECK(kind IN ('claude', 'codex', 'copilot', 'local')),
                    badge TEXT NOT NULL, colour TEXT NOT NULL, defaultModel TEXT NOT NULL,
                    defaultEffort TEXT NOT NULL, configDirectory TEXT, sortOrder INTEGER NOT NULL,
                    createdAt DATETIME NOT NULL, isDeleted BOOLEAN NOT NULL DEFAULT 0
                );
                INSERT INTO agentProviderProfile SELECT * FROM agentProviderProfile_legacy;
                DROP TABLE agentProviderProfile_legacy;
                """)
        }
        m.registerMigration("v57-drop-legacy-chat-layer") { db in
            // D49: Aitvaras keeps only its own chats. Imported sessions and rows
            // from the retired Claude/Codex chat layer are dropped, not converted.
            for trigger in ["workspaceFrontierChatInsert", "workspaceFrontierChatContextUpdate",
                            "workspaceFrontierProjectContextUpdate", "workspaceCodexProjectHidden",
                            "workspaceCodexChatArchived"] {
                try db.execute(sql: "DROP TRIGGER IF EXISTS \(trigger)")
            }
            // Children before parents, so foreign keys never see an orphan.
            for table in ["workspaceClaudeHistoryObservation", "workspaceClaudeMessageIdentity",
                          "workspaceClaudeTurn", "workspaceClaudeSession",
                          "workspaceCodexNativeItem", "workspaceCodexNativeProjection",
                          "workspaceCodexNativeAuthorization", "workspaceCodexNativeOperationEvent",
                          "workspaceCodexNativeOperation", "workspaceCodexNativeObservation",
                          "workspaceCodexChatLink", "workspaceCodexProjectLink",
                          "workspaceFrontierTurn", "workspaceFrontierSession", "workspaceFrontierContextState",
                          "workspaceNativeRevision", "workspaceNativeMessage", "workspaceNativeSnapshot",
                          "workspaceSessionLink", "workspaceProjectLink", "workspaceHandover"] {
                try db.execute(sql: "DROP TABLE IF EXISTS \(table)")
            }
        }
        return m
    }

    /// Only a journal-owned input proves which UUID Claude was sent. Native
    /// imports and inherited fork rows may legitimately have different IDs.
    private static func repairClaudeUserIdentities(in db: Database) throws {
        // Frozen column projections: future record fields must not affect an
        // upgrade from the schema this migration was written for.
        let rows = try Row.fetchAll(db, sql: """
            SELECT id, chatID, sessionID, nativeMessageID, payloadJSON
            FROM agentTranscriptEntry
            WHERE provider = 'claude' AND kind = 'user' AND nativeMessageID IS NOT NULL
            """)
        func journal(_ id: UUID) throws -> Row? {
            try Row.fetchOne(db, sql: "SELECT id, chatID, sessionID FROM agentTurn WHERE id = ?", arguments: [id])
        }
        for row in rows {
            let rowID: UUID = row["id"], chatID: UUID = row["chatID"]
            let nativeText: String? = row["nativeMessageID"], owningSession: UUID? = row["sessionID"]
            guard let nativeID = nativeText.flatMap(UUID.init(uuidString:)),
                  let sessionID = owningSession,
                  let session = try Row.fetchOne(db, sql: "SELECT provider, chatID FROM agentChatSession WHERE id = ?", arguments: [sessionID]),
                  session["provider"] as String == "claude", session["chatID"] as UUID == chatID else { continue }
            let payload: [String: JSONValue]
            if let json: String = row["payloadJSON"] {
                guard case .object(let object)? = JSONValue.parse(json) else { continue }
                payload = object
            } else { payload = [:] }
            guard payload["forkInheritedForSession"] == nil, payload["forkSourceEntryID"] == nil,
                  payload["legacyID"] == nil else { continue }
            let metadataInput: UUID?
            if let value = payload["journalInputID"] {
                guard let id = value.stringValue.flatMap(UUID.init(uuidString:)) else { continue }
                metadataInput = id
            } else { metadataInput = nil }
            let historyInput: UUID?
            if let history = payload["nativeHistory"] {
                guard case .object = history,
                      let id = history["itemID"]?.stringValue.flatMap(UUID.init(uuidString:)) else { continue }
                historyInput = id
            } else { historyInput = nil }
            let turn: Row
            if let own = try journal(rowID) {
                guard metadataInput == nil || metadataInput == own["id"] as UUID else { continue }
                turn = own
            } else {
                guard let metadataInput, historyInput == metadataInput,
                      let linked = try journal(metadataInput) else { continue }
                turn = linked
            }
            let turnID: UUID = turn["id"], turnChatID: UUID = turn["chatID"], turnSessionID: UUID = turn["sessionID"]
            guard turnChatID == chatID, turnSessionID == sessionID,
                  historyInput == nil || historyInput == turnID,
                  nativeID != turnID else { continue }
            // Intentionally bypass saveEntry's immutable-identity guard only in
            // this migration. Record encoding keeps all UUID columns intact.
            try Table<Row>("agentTranscriptEntry").filter(Column("id") == rowID)
                .updateAll(db, Column("nativeMessageID").set(to: nil as String?))
        }
    }
}
