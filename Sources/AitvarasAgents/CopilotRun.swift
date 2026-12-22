import Foundation

actor CopilotRun: AgentRun {
    nonisolated let id = UUID()
    nonisolated let events: AsyncThrowingStream<AgentEvent, Error>
    private let continuation: AsyncThrowingStream<AgentEvent, Error>.Continuation
    private let wire: AgentWire
    private let workspace: URL
    private let instructions: String
    private var session: AgentSessionID?
    private var input: UUID?
    private var worker: Task<Void, Never>?
    private var acknowledged = false
    private var interrupting = false
    private var closed = false
    /// The wire fails its waiting requests before it reports the disconnect,
    /// so a turn can end on a dead wire while `closed` is still false.
    var isClosed: Bool {
        get async {
            if closed { return true }
            return await wire.failureReport != nil
        }
    }

    init(executable: URL, environment: [String: String], workspace: URL, instructions: String) {
        self.workspace = workspace
        self.instructions = instructions
        let arguments = ["--acp", "--stdio", "--model", "auto", "--available-tools=",
                         "--disable-builtin-mcps", "--disable-mcp-server=computer-use",
                         "--deny-tool=shell,read,write,url,memory", "--no-experimental",
                         "--no-custom-instructions", "--no-ask-user", "--no-auto-update",
                         "--disable-client-telemetry", "--sync-session=off"]
        wire = AgentWire(process: StreamingProcess(executable: executable, arguments: arguments,
            currentDirectory: workspace, environment: environment), format: .acp)
        (events, continuation) = AsyncThrowingStream.makeStream(bufferingPolicy: .bufferingOldest(4096))
    }

    static func validSessionID(_ value: String) -> Bool {
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-")
        return !value.isEmpty && value.utf8.count <= 160 && value.unicodeScalars.allSatisfy(allowed.contains)
    }

    func open(resume: AgentSessionID?) async throws {
        try await wire.open(receive: { [weak self] frame, id in await self?.receive(frame, id: id) },
                            disconnected: { [weak self] failure in await self?.disconnected(failure) })
        let capabilities = try await wire.request("initialize", .object([
            "protocolVersion": .number(1), "clientCapabilities": .object([:]),
            "clientInfo": .object(["name": .string("aitvaras"), "version": .string("1")])
        ]), timeout: .seconds(10))
        guard capabilities["protocolVersion"]?.int == 1 else { throw AgentFailure.unsupported }
        var parameters: [String: JSONValue] = ["cwd": .string(workspace.path), "mcpServers": .array([])]
        let nativeID: String
        if let resume {
            guard capabilities["agentCapabilities"]?["loadSession"]?.boolValue == true else { throw AgentFailure.unsupported }
            parameters["sessionId"] = .string(resume.nativeID)
            _ = try await wire.request("session/load", .object(parameters), timeout: .seconds(20))
            nativeID = resume.nativeID
        } else {
            let created = try await wire.request("session/new", .object(parameters), timeout: .seconds(15))
            guard let value = created["sessionId"]?.stringValue, Self.validSessionID(value) else {
                throw AgentFailure.invalidRequest
            }
            nativeID = value
        }
        guard !closed else { throw AgentFailure.offline }
        let session = AgentSessionID(provider: .copilot, profile: "default", nativeID: nativeID)
        self.session = session
        emit(.sessionStarted(session))
    }

    func send(_ input: AgentInput, willDeliver: @escaping @Sendable () async throws -> Void) async throws {
        guard let session, !closed, self.input == nil else { throw AgentFailure.invalidTransition }
        try input.validateComposerInput(provider: .copilot)
        guard input.mentions.isEmpty else { throw AgentFailure.unsupported }
        self.input = input.id
        acknowledged = false
        interrupting = false
        do { try await willDeliver() }
        catch {
            if self.input == input.id { self.input = nil }
            throw error
        }
        guard !closed, self.input == input.id else { throw AgentFailure.invalidTransition }
        // Copilot interprets leading slash commands locally. A text envelope
        // ensures literal prompts stay model input even when they begin with '/'.
        let message = "[Aitvaras chat message]\n" + input.text
        let text = instructions.isEmpty ? message
            : "[Aitvaras project instructions]\n" + instructions + "\n[End project instructions]\n\n" + message
        worker = Task { [weak self] in
            await self?.prompt(text, session: session, input: input.id)
        }
    }

    private func prompt(_ text: String, session: AgentSessionID, input: UUID) async {
        guard self.input == input, !closed else { return }
        do {
            let result = try await wire.request("session/prompt", .object([
                "sessionId": .string(session.nativeID),
                "prompt": .array([.object(["type": .string("text"), "text": .string(text)])])
            ]), timeout: .seconds(15 * 60))
            guard self.input == input, !closed else { return }
            switch result["stopReason"]?.stringValue {
            case "end_turn":
                acknowledge()
                finish(.completed)
            case "cancelled":
                finish(.interrupted)
            case "max_tokens", "max_turn_requests", "refusal":
                acknowledge()
                finish(.failed(.unsupported))
            default:
                finish(.failed(.invalidRequest))
            }
        } catch {
            guard self.input == input, !closed else { return }
            let report = await wire.failureReport ?? AgentFailureDiagnostics.capture(error)
            finish(.failed(report.failure), report: report)
        }
    }

    private func receive(_ frame: JSONValue, id: AgentRequestID?) async {
        let method = frame["method"]?.stringValue
        if let id {
            if method == "session/request_permission" {
                try? await wire.writeResponse(id: id, result: .object(["outcome": .object(["outcome": .string("cancelled")])]))
            } else {
                try? await wire.writeResponse(id: id, result: nil, error: true)
            }
            return
        }
        guard !closed, input != nil, let session, method == "session/update",
              let params = frame["params"], params["sessionId"]?.stringValue == session.nativeID,
              let update = params["update"], let kind = update["sessionUpdate"]?.stringValue else { return }
        if kind == "tool_call" || kind == "tool_call_update" {
            // Tools are disabled. Stop an unexpected call instead of treating
            // the frame as authorization or presenting fabricated tool output.
            await abort()
            return
        }
        guard update["content"]?["type"]?.stringValue == "text",
              let text = update["content"]?["text"]?.stringValue, !text.isEmpty else { return }
        // Copilot CLI reports this startup notice using a message chunk,
        // without the message identity that real model replies carry.
        if kind == "agent_message_chunk", update["messageId"] == nil, text.hasPrefix("Info: Disabled tools:") { return }
        switch kind {
        case "agent_message_chunk": acknowledge(); emit(.textDelta(text))
        case "agent_thought_chunk": acknowledge(); emit(.thinkingDelta(text))
        default: break
        }
    }

    func respond(to request: AgentRequest, with response: AgentResponse) throws { throw AgentFailure.unsupported }
    func setMode(_ mode: AgentMode) {} // This backend exposes no tools or permission levels.

    func interrupt() async throws {
        guard let session, input != nil, !closed, !interrupting else { return }
        interrupting = true
        // With no output yet, a transport stop also covers a prompt that
        // hasn't reached the wire. It avoids racing a cancel ahead of the send.
        guard acknowledged else {
            finish(.interrupted)
            await abort()
            return
        }
        try await wire.write(.object(["jsonrpc": .string("2.0"), "method": .string("session/cancel"),
                                     "params": .object(["sessionId": .string(session.nativeID)])]))
    }

    func shutdown() async throws {
        guard !closed else { return }
        closed = true
        worker?.cancel()
        continuation.finish()
        try await wire.close()
    }

    private func disconnected(_ report: AgentFailureReport) {
        guard !closed else { return }
        if input != nil { finish(.failed(report.failure), report: report) }
        closed = true
        worker?.cancel()
        continuation.finish(throwing: report.failure)
    }

    private func acknowledge() {
        guard !acknowledged else { return }
        acknowledged = true
        emit(.delivery(.acknowledged))
    }

    private func finish(_ outcome: AgentTurnOutcome, report: AgentFailureReport? = nil) {
        guard input != nil else { return }
        emit(.turnEnded(outcome), report: report)
        input = nil
        interrupting = false
        worker = nil
    }

    private func emit(_ kind: AgentEvent.Kind, report: AgentFailureReport? = nil) {
        guard !closed else { return }
        let scope = AgentEventScope(runID: id, session: session, inputID: input)
        guard case .enqueued = continuation.yield(.init(scope: scope, kind: kind, failureReport: report)) else {
            closed = true
            worker?.cancel()
            continuation.finish(throwing: AgentFailure.invalidTransition)
            Task { try? await wire.close() }
            return
        }
    }
}
