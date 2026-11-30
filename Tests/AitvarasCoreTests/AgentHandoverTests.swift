import Foundation
import Testing
import GRDB
import AitvarasCore
import AitvarasAgents
@testable import AitvarasStore

@Suite(.timeLimit(.minutes(2))) struct AgentHandoverTests {
    @Test func longHistoryAndLongGapsShareOneBoundedReceipt() throws {
        let stores = try inMemoryStores()
        var (chat, source) = try agentStoreChat(stores)
        source.sessionID = .init(provider: .claude, profile: "default", nativeID: "long-history")
        try stores.saveAgentSession(source)
        let copilot = AgentChatSession(chatID: chat.id, provider: .copilot, cwd: "/tmp", model: "fixture")
        try stores.saveAgentSession(copilot)
        let target = AgentChatSession(chatID: chat.id, provider: .codex, cwd: "/tmp", model: "fixture")
        try stores.saveAgentSession(target)
        // More than the UI's old 200-row page: every eligible row is counted.
        try stores.reconcileAgentHistory(session: source, entries: (0..<240).map {
            historyEntry(source, "m\($0)", "user", "earlier \($0) " + String(repeating: "ä🦊", count: 100))
        })
        try completedTurn(stores, session: copilot, prompt: "normalized question", reply: "normalized answer")
        let other = try agentStoreChat(stores, provider: .local)
        try completedTurn(stores, session: other.1, prompt: "other chat excluded", reply: "other reply")
        let context = try #require(try stores.agentContext(session: target))
        #expect(context.entryCount + context.omittedCount == 242)
        #expect(context.omittedCount > 0)
        #expect(context.text.utf8.count <= 16_000)
        #expect(context.text.contains("normalized answer"))
        #expect(!context.text.contains("other chat excluded"))
        #expect(context.sources?.count == 242)
        try acknowledge(stores, session: target, context: context)
        #expect(try stores.agentContext(session: target) == nil)
        // Local is stateless and includes completed history every time.
        let local = AgentChatSession(chatID: chat.id, provider: .local, cwd: "/tmp", model: "fixture")
        try stores.saveAgentSession(local)
        #expect(try stores.agentContext(session: local)?.sources?.count == 242)
    }

    @Test func correctedAndDeletedNativeHistoryInvalidatesAcknowledgedContext() throws {
        let stores = try inMemoryStores()
        var (chat, source) = try agentStoreChat(stores)
        source.sessionID = .init(provider: .claude, profile: "default", nativeID: "native")
        try stores.saveAgentSession(source)
        let target = AgentChatSession(chatID: chat.id, provider: .codex, cwd: "/tmp", model: "fixture")
        try stores.saveAgentSession(target)
        try stores.reconcileAgentHistory(session: source, entries: [historyEntry(source, "one", "user", "question"), historyEntry(source, "two", "assistant", "old answer")])
        try acknowledge(stores, session: target, context: try #require(try stores.agentContext(session: target)))
        #expect(try stores.agentContext(session: target) == nil)
        try stores.reconcileAgentHistory(session: source, entries: [historyEntry(source, "one", "user", "question"), historyEntry(source, "two", "assistant", "corrected answer")])
        let correction = try #require(try stores.agentContext(session: target))
        #expect(correction.text.contains("replaces earlier handover context"))
        #expect(correction.text.contains("corrected answer"))
        #expect(!correction.text.contains("old answer"))
        try acknowledge(stores, session: target, context: correction)
        try stores.reconcileAgentHistory(session: source, entries: [])
        let deletion = try #require(try stores.agentContext(session: target))
        #expect(deletion.entryCount == 0)
        #expect(deletion.text.contains("Canonical history correction"))
        try acknowledge(stores, session: target, context: deletion)
        #expect(try stores.agentContext(session: target) == nil)
        #expect(try stores.agentEntries(chatID: chat.id).isEmpty)
    }

    @Test func legacyPositionalReceiptRepeatsAndNativeReorderSendsCorrection() throws {
        let stores = try inMemoryStores()
        var (chat, source) = try agentStoreChat(stores)
        source.sessionID = .init(provider: .claude, profile: "default", nativeID: "native")
        try stores.saveAgentSession(source)
        let target = AgentChatSession(chatID: chat.id, provider: .codex, cwd: "/tmp", model: "fixture")
        try stores.saveAgentSession(target)
        let first = historyEntry(source, "first", "assistant", "first answer")
        let second = historyEntry(source, "second", "assistant", "second answer")
        try stores.reconcileAgentHistory(session: source, entries: [first, second])
        var old = try #require(try stores.agentContext(session: target)); old.sources = nil
        try acknowledge(stores, session: target, context: old)
        let repeated = try #require(try stores.agentContext(session: target))
        #expect(repeated.entryCount == 2)
        try acknowledge(stores, session: target, context: repeated)
        #expect(try stores.agentContext(session: target) == nil)
        try stores.reconcileAgentHistory(session: source, entries: [second, first])
        let reordered = try #require(try stores.agentContext(session: target))
        #expect(reordered.text.contains("Canonical history correction"))
        #expect(reordered.entryCount == 2)
        let secondRange = try #require(reordered.text.range(of: "second answer"))
        let firstRange = try #require(reordered.text.range(of: "first answer"))
        #expect(secondRange.lowerBound < firstRange.lowerBound)
    }

    @Test func nativeCompletionAndUnknownDeliveryNeverConsumeUnacknowledgedHandover() throws {
        let stores = try inMemoryStores()
        var (chat, source) = try agentStoreChat(stores)
        source.sessionID = .init(provider: .claude, profile: "default", nativeID: "native")
        try stores.saveAgentSession(source)
        let target = AgentChatSession(chatID: chat.id, provider: .codex, cwd: "/tmp", model: "fixture")
        try stores.saveAgentSession(target)
        try stores.reconcileAgentHistory(session: source, entries: [historyEntry(source, "done", "assistant", "completed"), historyEntry(source, "partial", "assistant", "unknown output", completed: false)])
        let context = try #require(try stores.agentContext(session: target))
        #expect(context.entryCount == 1)
        #expect(!context.text.contains("unknown output"))
        let input = AgentInput(text: context.wire(message: "current"))
        try stores.prepareAgentTurn(.init(input: input, chatID: chat.id, sessionID: target.id), context: context)
        try stores.advanceAgentDelivery(id: input.id, to: .deliveryUnknown)
        try stores.finishAgentTurn(id: input.id, state: .interrupted)
        #expect(try stores.agentContext(session: target) == context)
        try stores.recoverAgentTurns()
        #expect(try stores.agentContext(session: target) == context)
        #expect(try stores.agentTurn(id: input.id)?.delivery == .deliveryUnknown)
    }

    @Test(arguments: [AgentProvider.claude, .codex], [false, true])
    func stripOnlyExactAcknowledgedEnvelopeWithNativeIdentity(provider: AgentProvider, acknowledged: Bool) throws {
        let stores = try inMemoryStores()
        var (chat, session) = try agentStoreChat(stores, provider: provider)
        session.sessionID = .init(provider: provider, profile: "default", nativeID: "native")
        try stores.saveAgentSession(session)
        let context = try #require(ChatContextProjection.make(entries: [.init(chatID: chat.id, provider: .local, kind: "assistant", text: "context")], provider: provider))
        let input = AgentInput(text: context.wire(message: "question"))
        try stores.prepareAgentTurn(.init(input: input, chatID: chat.id, sessionID: session.id), context: context)
        _ = try stores.saveAgentEntry(.init(id: input.id, chatID: chat.id, provider: provider, kind: "user", text: "question",
            payloadJSON: JSONValue.object(["nativeTurnID": .string("turn")]).jsonString, sessionID: session.id, nativeMessageID: "user"))
        try stores.advanceAgentDelivery(id: input.id, to: .deliveryUnknown)
        if acknowledged { try stores.advanceAgentDelivery(id: input.id, to: .acknowledged) }
        try stores.finishAgentTurn(id: input.id, state: .completed)
        let exact = historyEntry(session, "user", "user", input.text, turnID: "turn")
        try stores.reconcileAgentHistory(session: session, entries: [exact])
        #expect(try stores.agentEntries(chatID: chat.id).first?.text == (acknowledged ? "question" : input.text))
        try stores.reconcileAgentHistory(session: session, entries: [exact])
        #expect(try stores.agentEntries(chatID: chat.id).first?.text == (acknowledged ? "question" : input.text))
        var edited = exact; edited.text += " edited"
        try stores.reconcileAgentHistory(session: session, entries: [edited])
        #expect(try stores.agentEntries(chatID: chat.id).first?.text == edited.text)
        let spoof = historyEntry(session, "someone-else", "user", input.text, turnID: "turn")
        try stores.reconcileAgentHistory(session: session, entries: [spoof])
        #expect(try stores.agentEntries(chatID: chat.id).first?.text == input.text)
    }
}

private func acknowledge(_ stores: Stores, session: AgentChatSession, context: ChatContextProjection) throws {
    let input = AgentInput(text: context.wire(message: "next"))
    try stores.prepareAgentTurn(.init(input: input, chatID: session.chatID, sessionID: session.id), context: context)
    try stores.advanceAgentDelivery(id: input.id, to: .deliveryUnknown)
    try stores.advanceAgentDelivery(id: input.id, to: .acknowledged)
    try stores.finishAgentTurn(id: input.id, state: .completed)
}
