import AitvarasCore
import AppKit
import SwiftUI
@testable import AitvarasMacUI
import XCTest

/// What is sent while a turn runs, through the composer on screen
/// (composer.md, "Sending during a turn").
@MainActor
final class WaitingMessageTests: XCTestCase {
    private var directory: URL!
    private var core: NotingCore!
    private var session: AppSession!
    private var clis: StandInCLIs!
    private var window: NSWindow!
    private var host: NSView!

    /// A chat whose turn runs, as far as the app knows.
    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-waiting-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        clis = try StandInCLIs(in: directory)
        let notifier = MacNotifier(enabled: false)
        let real = try AitvarasCore.open(
            options: CoreOptions(
                dbPath: directory.appendingPathComponent("core.sqlite").path, frameMs: nil, agentsEnabled: false),
            notifications: notifier)
        core = NotingCore(unsafeFromHandle: real.uniffiCloneHandle())
        session = AppSession(core: core, notifier: notifier, microphone: FakeMicrophone())
        try await core.addAgent(agent: .claudeCode, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 && session.generalProjectId != nil }
        _ = await session.startChat(in: nil, agent: .claudeCode, text: "Hello")
        try await until("the end of the turn") { session.chats.rows.first?.state == .failed }
        var row = try XCTUnwrap(session.chats.rows.first)
        row.state = .running
        session.chats.apply([.reset(chats: [row])])
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 700, height: 500), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        host = NSHostingView(rootView: ChatPane(session: session))
        window.contentView = host
        window.orderBack(nil)
        try await until("the message field") { field != nil }
    }

    override func tearDown() async throws {
        window?.close()
        await session?.close()
        (session, core, window, host) = (nil, nil, nil, nil)
        clis?.remove()
        try? FileManager.default.removeItem(at: directory)
    }

    private func until(_ what: String, _ holds: () -> Bool) async throws {
        for _ in 0..<2000 where !holds() { try await Task.sleep(for: .milliseconds(5)) }
        guard holds() else {
            XCTFail("timed out waiting for \(what)")
            throw CancellationError()
        }
    }

    private var field: PastingTextView? {
        func find(in view: NSView) -> PastingTextView? {
            view as? PastingTextView ?? view.subviews.lazy.compactMap(find).first
        }
        host.layoutSubtreeIfNeeded()
        return find(in: host)
    }

    func testReturnMakesTheMessageWait() async throws {
        session.draft.text = "typed"
        try await until("the text") { field?.string == "typed" }
        field?.doCommand(by: #selector(NSResponder.insertNewline(_:)))
        try await until("the send") { !core.sent.isEmpty }
        XCTAssertEqual(core.sent, [NotingCore.Sent(text: "typed", timing: .afterTurn)])
    }

    /// Return while it records ends the recording, and its text goes out by
    /// itself. That is a message like any other.
    func testReturnWhileRecordingMakesTheMessageWait() async throws {
        let draft = session.draft
        let place = draft.place
        func show(_ recordings: [DictationRecording]) {
            session.dictation.apply(DictationView(
                model: SpeechModel(name: "M", size: 1, state: .ready), recordings: recordings))
        }
        show([])
        await session.dictation.start(in: draft)
        try await until("the recording in the field's place") { field == nil }
        let key = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
        XCTAssertTrue(host.performKeyEquivalent(with: key))
        try await until("the end of the recording") { core.finished == [true] }
        XCTAssertEqual(core.sent, [], "nothing goes out before the text is there")
        show([DictationRecording(id: "r1", place: place, seconds: 3, stage: .text(text: "said", changes: [], send: true))])
        try await until("the send") { !core.sent.isEmpty }
        XCTAssertEqual(core.sent, [NotingCore.Sent(text: "said", timing: .afterTurn)])
    }

    /// A server the agent started and a waiting message stand above the
    /// composer together: each takes its room.
    func testAWaitingMessageAndARunningServerStandTogether() async throws {
        let transcript = try XCTUnwrap(session.openChat).transcript
        // The transcript ends above the bar, so its inset is the bar's height.
        func bar() -> CGFloat {
            host.layoutSubtreeIfNeeded()
            return transcript.scrollView.contentInsets.bottom
        }
        func height(_ queue: [QueuedMessage], _ servers: [ServerView]) async throws -> CGFloat {
            transcript.state.live.queue = queue
            transcript.state.live.servers = servers
            try await Task.sleep(for: .milliseconds(300))
            return bar()
        }
        let queue = [QueuedMessage(id: "a", text: "Then this", held: false, waitingOn: nil, fitsTurn: true)]
        let servers = [ServerView(id: 1, title: "Server on port 3000", command: "npm run dev", startedMs: 1_000_000)]
        let none = try await height([], [])
        let message = try await height(queue, []) - none
        let server = try await height([], servers) - none
        let both = try await height(queue, servers) - none
        XCTAssertGreaterThan(message, 15)
        XCTAssertGreaterThan(server, 10)
        XCTAssertEqual(both, message + server, accuracy: 1)
    }
}

/// The real core, but what is sent is only noted, and dictation needs no model.
private final class NotingCore: AitvarasCore, @unchecked Sendable {
    struct Sent: Equatable {
        let text: String
        let timing: SendTiming
    }

    private let lock = NSLock()
    private var messages: [Sent] = []
    private var ends: [Bool] = []
    var sent: [Sent] { lock.withLock { messages } }
    /// Whether each recording that ended is to be sent.
    var finished: [Bool] { lock.withLock { ends } }

    override func sendMessageWith(
        chatId: String, text: String, attachments: [String], timing: SendTiming
    ) async throws {
        lock.withLock { messages.append(Sent(text: text, timing: timing)) }
    }

    override func beginDictation(place: DraftPlace) async throws -> String { "r1" }
    override func appendDictation(id: String, sound: Data) throws -> Bool { true }
    override func finishDictation(id: String, send: Bool) async throws { lock.withLock { ends.append(send) } }
    override func discardDictation(id: String) async throws {}
}
