import Foundation
import Testing
@testable import AitvarasAgents

@Suite(.timeLimit(.minutes(1)))
struct CopilotBackendTests {
    private static let session = AgentSessionID(
        provider: .copilot, profile: "default", nativeID: "11111111-1111-4111-8111-111111111111")

    private static let inheritedOverrides = [
        "GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN",
        "COPILOT_GITHUB_TOKEN", "COPILOT_PROVIDER_API_KEY", "COPILOT_ALLOW_ALL",
        "COPILOT_CUSTOM_INSTRUCTIONS_DIRS", "GH_HOST", "COPILOT_GH_HOST"
    ]

    private static let launchIsolation = #"""
home = os.environ['COPILOT_HOME']
assert os.path.realpath(home) == os.path.realpath(os.path.join(root, 'profile', 'home'))
assert os.path.realpath(os.environ['GH_CONFIG_DIR']) == os.path.realpath(os.path.join(root, 'profile', 'gh'))
for name in '\#(inheritedOverrides.joined(separator: " "))'.split():
    assert name not in os.environ
"""#

    private static let acp = #"""
session = '11111111-1111-4111-8111-111111111111'

def reply(request, result):
    emit({'jsonrpc':'2.0', 'id':request['id'], 'result':result})

def request(method):
    frame = read()
    if frame.get('jsonrpc') != '2.0' or frame.get('method') != method:
        fail(method, frame)
    return frame

def update(kind, text):
    emit({'jsonrpc':'2.0', 'method':'session/update', 'params':{'sessionId':session,
        'update':{'sessionUpdate':kind, 'content':{'type':'text', 'text':text}}}})

assert '--acp' in sys.argv and '--stdio' in sys.argv
assert '--no-custom-instructions' in sys.argv
assert '--available-tools=' in sys.argv
with open(os.path.join(home, 'settings.json')) as settings_file:
    settings = json.load(settings_file)
    assert settings['disableAllHooks'] is True and settings['storeTokenPlaintext'] is False
r = request('initialize')
assert r['params']['protocolVersion'] == 1
reply(r, {'protocolVersion':1, 'agentCapabilities':{'loadSession':True, 'sessionCapabilities':{'close':{}}},
    'authMethods':[{'id':'copilot-login', 'name':'Sign in to GitHub Copilot'}]})

def check_session(request):
    cwd = request['params']['cwd']
    assert os.path.isabs(cwd) and os.path.isdir(cwd)
    assert os.path.realpath(cwd) != os.path.realpath(os.path.join(root, 'requested-project'))
    assert request['params']['mcpServers'] == []
"""#

    private func fixture(_ script: String) throws -> BackendExecutableFixture {
        try BackendExecutableFixture(timeoutSeconds: 15, script: Self.launchIsolation + "\n" + Self.acp + "\n" + script)
    }

    private func backend(_ fixture: BackendExecutableFixture) -> CopilotBackend {
        var environment = fixture.environment
        for name in Self.inheritedOverrides + ["COPILOT_HOME", "GH_CONFIG_DIR"] {
            environment[name] = "strip-this-synthetic-setting"
        }
        return CopilotBackend(executable: fixture.executable, environment: environment,
                              configurationDirectory: fixture.directory.appendingPathComponent("profile"))
    }

    private func configuration(_ fixture: BackendExecutableFixture, resume: AgentSessionID? = nil) throws
        -> AgentSessionConfiguration {
        let project = fixture.directory.appendingPathComponent("requested-project", isDirectory: true)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        return .init(directory: project, resume: resume, model: "auto")
    }

    @Test func crashedRunIsClosedOnceItsTurnHasEnded() async throws {
        let fixture = try fixture(#"""
r = request('session/new')
check_session(r)
reply(r, {'sessionId':session})
request('session/prompt')
sys.exit(7)
"""#)
        defer { fixture.remove() }
        let run = try await backend(fixture).start(configuration(fixture))
        #expect(await !run.isClosed)
        try await run.send(.init(text: "Start"), willDeliver: {})
        #expect(await isClosedAtTurnEnd(run) == true)
        try? await run.shutdown()
    }

    @Test func missingBinaryReportsNotInstalled() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let backend = CopilotBackend(executable: directory.appendingPathComponent("copilot"),
            environment: ["PATH": "/usr/bin:/bin"], configurationDirectory: directory)
        #expect(try await backend.status().installed == false)
    }

    @Test func officialLoginOwnsBrowserWithoutForwardingURLs() async throws {
        let fixture = try BackendExecutableFixture(timeoutSeconds: 15, script: Self.launchIsolation + "\n" + #"""
assert sys.argv[1:] == ['login', '--web-flow', '--host', 'https://github.com']
open('done', 'w').close()
print('Open https://github.com/login/oauth/authorize in your browser', flush=True)
"""#)
        defer { fixture.remove() }
        let backend = backend(fixture)
        try await ProviderSignIn.run(backend: backend, timeout: .seconds(10)) { _ in
            Issue.record("Copilot's CLI already owns browser sign-in.")
        }
        try fixture.assertComplete()
    }

    @Test func signedOutProbeDoesNotSendPrompt() async throws {
        let fixture = try fixture(#"""
r = request('session/new')
check_session(r)
open('done', 'w').close()
emit({'jsonrpc':'2.0', 'id':r['id'], 'error':{'code':-32000, 'message':'Authentication required'}})
if sys.stdin.readline():
    fail('EOF after signed-out response', 'unexpected request')
"""#)
        defer { fixture.remove() }
        let backend = backend(fixture)
        let status = try await backend.status()
        #expect(status.installed)
        #expect(status.authentication == .signedOut)
        try fixture.assertComplete()
        await #expect(throws: AgentFailure.authRequired) {
            _ = try await backend.start(configuration(fixture))
        }
    }

    @Test func authenticatedProbeReportsReadyAndOffersAutomaticModel() async throws {
        let fixture = try fixture(#"""
r = request('session/new')
check_session(r)
open('done', 'w').close()
reply(r, {'sessionId':session})
line = sys.stdin.readline()
if line:
    close = json.loads(line)
    if close['method'] != 'session/close':
        fail('session/close or EOF after readiness probe', close)
    reply(close, {})
"""#)
        defer { fixture.remove() }
        let backend = backend(fixture)
        let status = try await backend.status()
        #expect(status.installed)
        #expect(status.authentication == .subscription)
        #expect(!status.capabilities.contains(.tools))
        #expect(await backend.models().map(\.id) == ["auto"])
        try fixture.assertComplete()
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["AITVARAS_TEST_COPILOT_BIN"] != nil))
    func realCLICanReportSignedOutOffline() async throws {
        let path = try #require(ProcessInfo.processInfo.environment["AITVARAS_TEST_COPILOT_BIN"])
        try #require(path.hasPrefix("/") && FileManager.default.isExecutableFile(atPath: path))
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("copilot-cli-check-\(UUID())", isDirectory: true)
        let home = directory.appendingPathComponent("home", isDirectory: true)
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let wrapper = directory.appendingPathComponent("copilot")
        let quotedPath = "'" + path.replacingOccurrences(of: "'", with: "'\\''") + "'"
        let script = """
        #!/bin/sh
        exec /usr/bin/sandbox-exec -p '(version 1) (allow default) (deny network*)' \(quotedPath) "$@"
        """
        try Data(script.utf8).write(to: wrapper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: wrapper.path)
        let backend = CopilotBackend(executable: wrapper, environment: ["PATH": "/usr/bin:/bin", "HOME": home.path],
                                     configurationDirectory: directory.appendingPathComponent("profile"))
        let status = try await backend.status()
        #expect(status.installed)
        #expect(status.authentication == .signedOut)
    }

    @Test func deliversAfterDurableBarrierAndRejectsToolRequests() async throws {
        let fixture = try fixture(#"""
r = request('session/new')
check_session(r)
reply(r, {'sessionId':session})
while True:
    r = read()
    if r['method'] == 'session/close':
        reply(r, {})
        sys.stdin.read()
        sys.exit(0)
    if r['method'] != 'session/prompt':
        fail('session/prompt', r)
    if not os.path.isfile('delivery-authorized'):
        fail('durable barrier before prompt', 'prompt arrived before barrier')
    p = r['params']
    assert p['sessionId'] == session
    assert len(p['prompt']) == 1 and p['prompt'][0]['type'] == 'text'
    assert 'Which marker is present?' in p['prompt'][0]['text']
    break
emit({'jsonrpc':'2.0', 'id':9007199254740993, 'method':'session/request_permission', 'params':{
    'sessionId':session, 'toolCall':{'toolCallId':'example', 'title':'Synthetic request'},
    'options':[{'optionId':'allow', 'name':'Allow', 'kind':'allow_once'}]}})
assert read() == {'jsonrpc':'2.0', 'id':9007199254740993, 'result':{'outcome':{'outcome':'cancelled'}}}
emit({'jsonrpc':'2.0', 'id':'example-fs', 'method':'fs/read_text_file', 'params':{
    'sessionId':session, 'path':'/example.txt'}})
denied = read()
assert denied['jsonrpc'] == '2.0' and denied['id'] == 'example-fs' and denied['error']['code'] == -32601
update('agent_message_chunk', 'Info: Disabled tools: synthetic notice')
update('agent_thought_chunk', 'Synthetic thought')
update('agent_message_chunk', 'Test ')
update('agent_message_chunk', 'marker.')
reply(r, {'stopReason':'end_turn'})
done()
"""#)
        defer { fixture.remove() }
        let backend = backend(fixture)
        let run = try await backend.start(configuration(fixture))
        let input = AgentInput(text: "Which marker is present?")
        let barrier = fixture.directory.appendingPathComponent("delivery-authorized")

        await #expect(throws: BarrierFailure.self) {
            try await run.send(.init(text: "The journal rejected this input."), willDeliver: { throw BarrierFailure() })
        }
        try await run.send(input, willDeliver: { try Data().write(to: barrier) })
        let events = try await collectTurn(run)
        #expect(events.contains { $0.kind == .sessionStarted(Self.session) })
        #expect(events.contains { $0.scope.inputID == input.id && $0.kind == .delivery(.acknowledged) })
        #expect(events.contains { $0.scope.inputID == input.id && $0.kind == .thinkingDelta("Synthetic thought") })
        let text = events.compactMap { event -> String? in
            if case .textDelta(let text) = event.kind { return text }
            return nil
        }.joined()
        #expect(text == "Test marker.")
        #expect(events.last?.kind == .turnEnded(.completed))
        try fixture.assertComplete()
        try await run.shutdown()
    }

    @Test func resumesIsolatedSessionAndCancelsActiveTurn() async throws {
        let fixture = try fixture(#"""
r = read()
if r['method'] == 'session/new':
    check_session(r)
    reply(r, {'sessionId':session})
    close = read()
    assert close['method'] == 'session/close'
    reply(close, {})
    sys.stdin.read()
    sys.exit(0)
assert r['jsonrpc'] == '2.0' and r['method'] == 'session/load'
check_session(r)
assert r['params']['sessionId'] == session
update('agent_message_chunk', 'Replayed text must stay out of the new turn')
reply(r, {})
prompt = request('session/prompt')
assert prompt['params']['sessionId'] == session
text = prompt['params']['prompt'][0]['text']
assert not text.lstrip().startswith('/') and text.endswith('/context')
update('agent_message_chunk', 'Partial response')
cancel = request('session/cancel')
assert 'id' not in cancel and cancel['params']['sessionId'] == session
reply(prompt, {'stopReason':'cancelled'})
done()
"""#)
        defer { fixture.remove() }
        let backend = backend(fixture)
        let run = try await backend.start(configuration(fixture, resume: Self.session))
        let input = AgentInput(text: "/context")
        try await run.send(input, willDeliver: {})
        let events = try await collectTurn(run, interrupt: true)
        #expect(events.contains { $0.kind == .sessionStarted(Self.session) })
        #expect(events.contains { $0.scope.inputID == input.id && $0.kind == .textDelta("Partial response") })
        #expect(!events.contains { $0.kind == .textDelta("Replayed text must stay out of the new turn") })
        #expect(events.last?.kind == .turnEnded(.interrupted))
        try fixture.assertComplete()
        try await run.shutdown()
    }

    private struct BarrierFailure: Error {}
}
