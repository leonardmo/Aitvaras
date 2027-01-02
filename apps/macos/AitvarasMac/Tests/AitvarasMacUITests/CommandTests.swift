import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// Stands in for the core: what it was told, and what it answers.
private final class Runner: CommandRunner, @unchecked Sendable {
    // Only used on the main thread.
    var clicks: [RunCommand] = []
    var forgotten: [String] = []
    var typed: [TerminalInput] = []
    var sent: [String] = []
    var stopped: [String] = []
    var sizes: [[UInt16]] = []
    var answer: (RunCommand) throws -> CommandStart = { _ in .runs(run: "r1") }

    @MainActor func runCommand(click: RunCommand) async throws -> CommandStart {
        clicks.append(click)
        return try answer(click)
    }
    var stop = CommandStop.asked
    @MainActor func stopCommand(runId: String) async throws -> CommandStop {
        stopped.append(runId)
        return stop
    }
    func forgetCommand(runId: String) throws { forgotten.append(runId) }
    var refusesOutput = false
    @MainActor func sendCommandOutput(runId: String) async throws {
        sent.append(runId)
        if refusesOutput { throw CoreError.NotFound(message: "Gone.") }
    }
    func resizeCommand(runId: String, columns: UInt16, rows: UInt16) throws { sizes.append([columns, rows]) }
    func typeIntoCommand(runId: String, input: TerminalInput) throws { typed.append(input) }
    func subscribeCommandOutput(runId: String, listener: any TerminalListener) throws -> ScreenSubscription {
        throw CoreError.NotFound(message: "No output here.")
    }
}

@MainActor
final class CommandTests: XCTestCase {
    private let suggested = SuggestedCommand(chat: "c", seq: 4, command: "npm test")
    private var runner = Runner()
    private var commands: AitvarasMacUI.Commands!
    private var time = ContinuousClock.now
    private var reported: [Error] = []

    override func setUp() async throws {
        _ = NSApplication.shared
        runner = Runner()
        commands = AitvarasMacUI.Commands(core: runner) { [unowned self] in reported.append($0) }
        reported = []
        time = .now
        commands.now = { [unowned self] in time }
    }

    override func tearDown() async throws {
        XCTAssertTrue(reported.isEmpty, "nothing to report")
    }

    private func row(_ id: String = "r1", _ state: CommandState = .running, running: Bool = true) -> CommandRow {
        CommandRow(
            id: id, chat: "c", seq: 4, command: "npm test", folder: "website", startedMs: 1, endedMs: running ? nil : 2,
            running: running, state: state)
    }

    /// Lets the presses' tasks finish.
    private func settle() async { for _ in 0..<20 { await Task.yield() } }

    // MARK: Starting

    func testADoubleClickStartsOnce() async {
        commands.press(suggested)
        commands.press(suggested)
        await settle()
        XCTAssertEqual(runner.clicks.count, 1)
        XCTAssertFalse(runner.clicks[0].confirmed)
        XCTAssertEqual(commands.panels["c"], .run("r1"))
        // It runs now: a press opens its panel and starts nothing.
        commands.show([row()])
        XCTAssertEqual(commands.button(for: suggested), .show)
        commands.press(suggested)
        await settle()
        XCTAssertEqual(runner.clicks.count, 1)
    }

    /// `echo x >> notes` is over before the second press.
    func testADoubleClickRunsAQuickCommandOnce() async {
        for rowArrived in [true, false] {
            runner.clicks = []
            commands.press(suggested)
            await settle()
            if rowArrived {
                commands.show([row()])
                commands.show([row("r1", .ended(code: 0), running: false)])
            }
            time += .milliseconds(200)
            commands.press(suggested)
            await settle()
            XCTAssertEqual(runner.clicks.count, 1)
            time += .seconds(1)
            commands.press(suggested)
            await settle()
            XCTAssertEqual(runner.clicks.count, 2, "a new press runs it again")
            commands.show([])
            time += .seconds(1)
        }
    }

    func testTheEndOfADoubleClickOnRunStopsNothing() async {
        commands.press(suggested)
        await settle()
        commands.show([row()])
        commands.stop(row())
        await settle()
        XCTAssertEqual(runner.stopped, [])
        time += .milliseconds(500)
        commands.stop(row())
        await settle()
        XCTAssertEqual(runner.stopped, ["r1"])
    }

    func testARiskyCommandNeedsASecondClickThatIsNotTheEndOfADoubleClick() async {
        runner.answer = { $0.confirmed ? .runs(run: "r1") : .asks(warnings: ["Admin rights"], folder: "website") }
        commands.press(suggested)
        await settle()
        XCTAssertEqual(commands.panels["c"], .asks(suggested, warnings: ["Admin rights"], folder: "website"))
        time += .milliseconds(499)
        commands.confirm(in: "c")
        await settle()
        XCTAssertEqual(runner.clicks.count, 1, "too soon")
        time += .milliseconds(1)
        commands.confirm(in: "c")
        await settle()
        XCTAssertEqual(runner.clicks.map(\.confirmed), [false, true])
        XCTAssertNotEqual(runner.clicks[0].click, runner.clicks[1].click)
        XCTAssertEqual(commands.panels["c"], .run("r1"))
        // Nothing is asked any more, so there is nothing to confirm.
        time += .seconds(5)
        commands.confirm(in: "c")
        await settle()
        XCTAssertEqual(runner.clicks.count, 2)
    }

    func testARefusalSaysWhyAndStartsNothing() async {
        runner.answer = { _ in throw CoreError.Invalid(message: "This chat's folder is gone.") }
        commands.press(suggested)
        await settle()
        XCTAssertEqual(commands.panels["c"], .failed(suggested, reason: "This chat's folder is gone."))
    }

    func testRunAgainIgnoresThePressMeantForStop() async {
        commands.press(suggested)
        await settle()
        commands.show([row()])
        time += .seconds(9)
        commands.runAgain(in: "c")
        await settle()
        XCTAssertEqual(runner.clicks.count, 1, "it still runs")
        commands.show([row("r1", .ended(code: 0), running: false)])
        commands.runAgain(in: "c")
        await settle()
        XCTAssertEqual(runner.clicks.count, 1, "it ended just now")
        time += .milliseconds(500)
        commands.runAgain(in: "c")
        await settle()
        XCTAssertEqual(runner.clicks.count, 2)
        XCTAssertFalse(runner.clicks[1].confirmed, "a risky one asks again")
    }

    func testAPressMeantForStopSendsNothing() async {
        commands.press(suggested)
        await settle()
        commands.show([row()])
        time += .seconds(9)
        let ended = row("r1", .ended(code: 0), running: false)
        commands.show([ended])
        var told = 0
        commands.send(ended) { told += 1 }
        await settle()
        XCTAssertEqual(runner.sent, [])
        time += .milliseconds(500)
        commands.send(ended) { told += 1 }
        await settle()
        XCTAssertEqual(runner.sent, ["r1"])
        XCTAssertEqual(told, 1)
    }

    func testADoublePressSendsTheOutputOnce() async {
        commands.show([row()])
        time += .seconds(9)
        runner.refusesOutput = true
        var told = 0
        for _ in 0..<2 { commands.send(row()) { told += 1 } }
        await settle()
        XCTAssertEqual(runner.sent, ["r1"])
        XCTAssertEqual(told, 0, "it didn't get there")
        XCTAssertEqual(reported.count, 1)
        reported = []
        // So the button sends again.
        runner.refusesOutput = false
        commands.send(row()) { told += 1 }
        await settle()
        XCTAssertEqual(runner.sent, ["r1", "r1"])
        XCTAssertEqual(told, 1)
    }

    func testWhatArrivesNeverStartsAnything() async {
        commands.show([row()])
        commands.show([row("r1", .ended(code: 1), running: false)])
        commands.show([])
        await settle()
        XCTAssertTrue(runner.clicks.isEmpty)
        XCTAssertTrue(commands.panels.isEmpty, "and opens no panel")
    }

    // MARK: Closing and quitting

    func testClosingKeepsWhatRunsAndForgetsWhatEnded() async {
        commands.press(suggested)
        await settle()
        commands.show([row()])
        commands.close("c")
        XCTAssertEqual(runner.forgotten, [])
        XCTAssertEqual(commands.running(in: "c")?.id, "r1")
        XCTAssertEqual(commands.quitQuestion, "Quit and stop 1 command?")
        // It ends unseen: the button leads to its output, not to a new run.
        commands.show([row("r1", .ended(code: 0), running: false)])
        XCTAssertNil(commands.quitQuestion)
        XCTAssertEqual(commands.button(for: suggested), .show)
        commands.press(suggested)
        XCTAssertEqual(commands.panels["c"], .run("r1"))
        XCTAssertEqual(commands.button(for: suggested), .again)
        commands.close("c")
        XCTAssertEqual(runner.forgotten, ["r1"])
    }

    func testAPanelGoesWithItsCommand() async {
        commands.press(suggested)
        await settle()
        commands.show([])
        XCTAssertEqual(commands.panels["c"], .run("r1"), "its row may still be on the way")
        commands.show([row()])
        commands.show([])
        XCTAssertNil(commands.panels["c"])
    }

    func testNothingIsTypedIntoACommandThatEnded() {
        commands.show([row("r1", .ended(code: 0), running: false)])
        commands.type(.text(text: "secret"), into: "r1")
        XCTAssertTrue(runner.typed.isEmpty)
    }

    // MARK: Another device (D43)

    private func onServer() -> AitvarasMacUI.Commands {
        let commands = AitvarasMacUI.Commands(core: runner, device: "Home server") { _ in XCTFail("nothing to report") }
        commands.now = { [unowned self] in time }
        return commands
    }

    func testTheButtonNamesTheDevice() {
        XCTAssertEqual(commands.title(for: suggested), "Run on this Mac")
        XCTAssertEqual(onServer().title(for: suggested), "Run on Home server")
    }

    func testWithoutAConnectionNothingIsTypedAndStopWaits() async {
        let server = onServer()
        server.press(suggested)
        await settle()
        server.show([row()])
        server.follow(device: "Home server", reach: .offline)
        XCTAssertEqual(server.head(row()), .away("Home server"))
        server.type(.text(text: "secret"), into: "r1")
        XCTAssertTrue(runner.typed.isEmpty)
        time += .seconds(1)
        runner.stop = .waits
        server.stop(row())
        await settle()
        XCTAssertEqual(server.head(row()).title, "Stops as soon as Home server answers")
        XCTAssertEqual(server.head(row()).foot, .stop(enabled: false))
        server.follow(device: "Home server", reach: .current)
        server.show([row("r1", .cantStop)])
        XCTAssertFalse(server.head(row("r1", .cantStop)).isAway, "it got the Stop")
        let stopped = row("r1", .stoppedByUser, running: false)
        server.show([stopped])
        XCTAssertEqual(server.head(stopped).title, "Stopped by you")
    }

    /// The answer to the click got lost, and the list has the command.
    func testACommandThatStartedAfterAllIsShown() async {
        runner.answer = { _ in throw CoreError.Unreachable(message: "No answer.") }
        let ended = row("r2", .ended(code: 0), running: false)
        let late = onServer()
        late.show([row("r1", .ended(code: 0), running: false)])
        late.press(suggested)
        late.press(suggested)
        await settle()
        guard case .run("r1") = late.panels["c"] else { return XCTFail("the earlier one is shown first") }
        time += .seconds(1)
        late.runAgain(in: "c")
        await settle()
        guard case .failed = late.panels["c"] else { return XCTFail("no answer") }
        late.show([row("r1", .ended(code: 0), running: false)])
        guard case .failed = late.panels["c"] else { return XCTFail("not an earlier one") }
        late.show([row("r1", .ended(code: 0), running: false), ended])
        XCTAssertEqual(late.panels["c"], .run("r2"))

        // The list was faster than the end of the wait.
        let early = onServer()
        early.press(suggested)
        early.show([ended])
        await settle()
        XCTAssertEqual(early.panels["c"], .run("r2"))
    }

    func testARunningCommandThatIsGoneSaysWhy() async {
        for (reach, reason) in [
            (DeviceReach.current, "It's unknown how this ended: Aitvaras on Home server quit, or the terminal was closed on another device."),
            (.notAllowed, "Home server doesn't let this Mac use it any more."),
        ] {
            let server = onServer()
            server.press(suggested)
            await settle()
            server.show([row()])
            if reach == .current { server.show([]) } else { server.follow(device: "Home server", reach: reach) }
            XCTAssertEqual(server.panels["c"], .failed(suggested, reason: reason))
            XCTAssertTrue(server.rows.isEmpty)
        }
    }

    func testEveryStateSaysWhatItIs() {
        XCTAssertEqual(TerminalHead(.ended(code: 0)).title, "Finished")
        XCTAssertEqual(TerminalHead(.ended(code: 127)).title, "Ended with code 127")
        XCTAssertEqual(TerminalHead(.ended(code: nil)).title, "Ended by a signal")
        XCTAssertEqual(TerminalHead(.stopping).foot, .stop(enabled: false))
        XCTAssertEqual(TerminalHead(.cantStop).foot, .stop(enabled: true))
        XCTAssertEqual(TerminalHead.asks(risky: false).foot, .confirm)
    }

    // MARK: The button

    func testOnlyAnOfferedCommandHasTheButton() async {
        let plain = CodeBlockView(code: "npm test", language: "bash", cut: false)
        XCTAssertNil(plain.runButton)
        let block = CodeBlockView(
            code: "npm test", language: "bash", cut: false, run: RunOffer(commands: commands, command: suggested))
        block.frame = NSRect(x: 0, y: 0, width: 400, height: 80)
        block.layoutSubtreeIfNeeded()
        let button = block.runButton!
        XCTAssertEqual(button.title, "Run on this Mac")
        XCTAssertFalse(button.acceptsFirstResponder)
        XCTAssertLessThan(button.frame.maxX, block.copyButton.frame.minX)
        button.performClick(nil)
        await settle()
        XCTAssertEqual(runner.clicks.map(\.command), ["npm test"])
        XCTAssertEqual(runner.clicks.first?.seq, 4)
        commands.show([row()])
        await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
        XCTAssertEqual(button.title, "Show")
    }

    func testTheLayoutOffersOnlyWhatTheCoreOffers() {
        func block(runs: Bool) -> MdBlock {
            MdBlock(quote: 0, depth: 0, marker: nil, kind: .code(language: "bash", code: "npm test", cut: false, runs: runs))
        }
        let offer = { [commands, suggested] (_: String) in RunOffer(commands: commands!, command: suggested) }
        for runs in [true, false] {
            guard case .code(_, _, _, let run) = MarkdownLayouts.part(block(runs: runs), color: .primary, offer: offer).content
            else { return XCTFail("a code block") }
            XCTAssertEqual(run != nil, runs)
        }
    }

    // MARK: The sidebar's mark

    /// The mark lies over the row's own button, in the list as it is.
    func testAClickOnTheMarkOpensTheTerminalAndOneBesideItTheChat() throws {
        var opened: [String] = []
        var actions = SidebarActions()
        actions.select = { _ in opened.append("chat") }
        actions.openCommand = { opened.append("terminal \($0.chat.id)") }
        let model = SidebarModel(
            projects: [GallerySample.project("website", "Website", "globe", [
                GallerySample.chat("c1", "Start the site", "chat", .finished),
            ])],
            selection: .chat("other"), marks: { _ in RowMarks(command: "npm start") }, now: GallerySample.now)
        let size = NSSize(width: AitvarasTokens.Layout.sidebarWidth, height: 200)
        let window = KeyWindow(
            contentRect: NSRect(origin: .zero, size: size), styleMask: .titled, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.contentView = NSHostingView(rootView: SidebarContent(
            model: model, actions: actions, appearance: GallerySample.appearance, listOnly: true,
            folded: GallerySample.folded, projectMenu: { _, _, _ in EmptyView() }, collapsed: [])
            .frame(width: size.width, height: size.height))
        window.orderFront(nil)
        RunLoop.main.run(until: .now + 0.5)

        func click(_ x: CGFloat, _ y: CGFloat) throws {
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                    with: type, location: NSPoint(x: x, y: y), modifierFlags: [],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
                    eventNumber: 0, clickCount: 1, pressure: 1)))
            }
            RunLoop.main.run(until: .now + 0.05)
        }
        // From below, the chat's row comes first.
        let row = try XCTUnwrap(stride(from: CGFloat(5), to: size.height, by: 10).first {
            try click(100, $0)
            return !opened.isEmpty
        })
        XCTAssertEqual(opened, ["chat"])
        opened = []
        for x in stride(from: size.width - 60, to: size.width, by: 4) { try click(x, row + 5) }
        XCTAssertGreaterThanOrEqual(opened.count { $0 == "terminal c1" }, Int(CommandMark.width / 4) - 1, "\(opened)")
        XCTAssertEqual(opened.first, "chat")
    }

    // MARK: The panel's place

    func testThePanelLiesOverTheChatWhereBothDoNotFit() {
        XCTAssertTrue(WithTerminal<Never>.place(width: 1_100, wanted: 420) == (420, false))
        XCTAssertTrue(WithTerminal<Never>.place(width: 700, wanted: 420) == (420, true))
        XCTAssertLessThan(WithTerminal<Never>.place(width: 400, wanted: 1_000).panel, 400)
    }
}

@MainActor
final class TerminalTests: XCTestCase {
    private func line(_ text: String, wrapped: Bool = false, _ change: (inout TerminalStyle) -> Void = { _ in }) -> TerminalLine {
        var style = TerminalStyle(
            color: nil, background: nil, bold: false, dim: false, italic: false, underline: false, inverse: false)
        change(&style)
        return TerminalLine(spans: text.isEmpty ? [] : [TerminalSpan(text: text, style: style)], wrapped: wrapped)
    }

    private func reset(_ lines: [String], cursor: TerminalCursor? = nil) -> TerminalPatch {
        .reset(first: 0, lines: lines.map { line($0) }, cursor: cursor, takesPaste: false)
    }

    // MARK: Output

    func testPatchesLeadToTheSameTextAsAFreshLoad() {
        let output = TerminalOutput()
        output.apply([reset(["one", "", "three"])])
        XCTAssertEqual(output.text.string, "one\n\nthree")
        output.apply([.lines(from: 2, lines: [line("3"), line("4")]), .trim(first: 1)])
        XCTAssertEqual(output.text.string, "\n3\n4")
        output.apply([.lines(from: 4, lines: [line("5")]), .trim(first: 3)])
        XCTAssertEqual(output.text.string, "4\n5")
        output.apply([.lines(from: 3, lines: [])])
        XCTAssertEqual(output.text.string, "")
        output.apply([.lines(from: 3, lines: [line("again")])])
        XCTAssertEqual(output.text.string, "again")
        // Numbers that fit nothing change nothing.
        output.apply([.lines(from: 1, lines: [line("x")]), .lines(from: 90, lines: [line("x")]), .trim(first: 2)])
        XCTAssertEqual(output.text.string, "again")
        output.apply([.trim(first: 90)])
        XCTAssertEqual(output.text.string, "")
        XCTAssertEqual(output.lineCount, 0)
    }

    func testLinesThatCameWhileSendingWerentSent() {
        let output = TerminalOutput()
        output.apply([reset(["one"])])
        let late = output.sending()
        output.apply([.lines(from: 1, lines: [line("two")])])
        late()
        XCTAssertFalse(output.sent)
        output.sending()()
        XCTAssertTrue(output.sent)
        output.apply([.lines(from: 2, lines: [line("three")])])
        XCTAssertFalse(output.sent)
        output.sending()()
        output.apply([reset(["much more"])])
        XCTAssertFalse(output.sent)
    }

    func testRandomPatchesEqualAFreshLoad() {
        var random = SystemRandomNumberGenerator()
        for _ in 0..<50 {
            let output = TerminalOutput()
            var lines: [String] = []
            var first: UInt64 = 0
            output.apply([reset([])])
            for _ in 0..<40 {
                let from = Int.random(in: 0...lines.count, using: &random)
                let new = (0..<Int.random(in: 0...4, using: &random)).map { _ in
                    String(repeating: "é", count: Int.random(in: 0...3, using: &random))
                }
                lines = lines[..<from] + new
                output.apply([.lines(from: first + UInt64(from), lines: new.map { line($0) })])
                let gone = Int.random(in: 0...max(0, lines.count / 3), using: &random)
                lines.removeFirst(gone)
                first += UInt64(gone)
                output.apply([.trim(first: first)])
                XCTAssertEqual(output.text.string, lines.joined(separator: "\n"))
                XCTAssertEqual(output.lineCount, lines.count)
            }
        }
    }

    func testACopyJoinsWhatOnlyTheNarrowTerminalSplit() {
        let output = TerminalOutput()
        output.apply([.reset(
            first: 0, lines: [line("https://exam", wrapped: true), line("ple.org"), line("end")], cursor: nil,
            takesPaste: false)])
        XCTAssertEqual(output.copy([NSRange(location: 0, length: output.text.length)]), "https://example.org\nend")
    }

    func testNewOutputCanBeSentAgain() {
        let output = TerminalOutput()
        output.apply([reset(["one"])])
        output.sending()()
        output.apply([.cursor(cursor: nil)])
        XCTAssertTrue(output.sent)
        output.apply([.lines(from: 1, lines: [line("two")])])
        XCTAssertFalse(output.sent)
    }

    func testOutputCannotHideTextInTheColorOfItsGround() throws {
        func colors(_ change: (inout TerminalStyle) -> Void) throws -> (text: NSColor, back: NSColor?) {
            var style = TerminalStyle(
                color: nil, background: nil, bold: false, dim: false, italic: false, underline: false, inverse: false)
            change(&style)
            let attributes = TerminalStyles.attributes(style)
            return (try XCTUnwrap(attributes[.foregroundColor] as? NSColor), attributes[.backgroundColor] as? NSColor)
        }
        let red = TerminalColor.rgb(red: 200, green: 0, blue: 0)
        let same = try colors { $0.color = red; $0.background = red }
        XCTAssertGreaterThanOrEqual(TerminalStyles.contrast(same.text, try XCTUnwrap(same.back)), 3)
        let ground = NSColor(srgbRed: 0.2275, green: 0.2275, blue: 0.2431, alpha: 1)
        let dark = try colors { $0.color = .rgb(red: 20, green: 20, blue: 20) }
        XCTAssertGreaterThanOrEqual(TerminalStyles.contrast(dark.text, ground), 3)
        let turned = try colors { $0.inverse = true }
        XCTAssertGreaterThanOrEqual(TerminalStyles.contrast(turned.text, try XCTUnwrap(turned.back)), 3)
    }

    func testOutputHasNothingToFollow() {
        let output = TerminalOutput()
        output.apply([reset(["see https://example.org and mail person@example.org"])])
        let view = shown(output).textView
        XCTAssertFalse(view.isAutomaticLinkDetectionEnabled)
        output.text.enumerateAttributes(in: NSRange(location: 0, length: output.text.length)) { attributes, _, _ in
            XCTAssertNil(attributes[.link])
            XCTAssertNil(attributes[.attachment])
        }
    }

    // MARK: Keys

    private var window: NSWindow?

    private func shown(_ output: TerminalOutput, height: CGFloat = 120) -> TerminalScrollView {
        _ = NSApplication.shared
        let view = TerminalScrollView()
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 420, height: height), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = view
        view.show(output)
        window.layoutIfNeeded()
        self.window = window
        return view
    }

    private func key(_ characters: String, code: UInt16 = 0, _ modifiers: NSEvent.ModifierFlags = []) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0, windowNumber: 0, context: nil,
            characters: characters, charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code))
    }

    func testKeysAreNamed() throws {
        XCTAssertEqual(TerminalTextView.input(for: try key("\r", code: 36)), .key(key: .enter))
        XCTAssertEqual(TerminalTextView.input(for: try key("\u{7F}", code: 51)), .key(key: .backspace))
        XCTAssertEqual(TerminalTextView.input(for: try key("\u{1B}", code: 53)), .key(key: .escape))
        XCTAssertEqual(TerminalTextView.input(for: try key("\u{F700}", code: 126, .function)), .key(key: .up))
        XCTAssertEqual(TerminalTextView.input(for: try key("\t", code: 48)), .key(key: .tab))
        XCTAssertEqual(TerminalTextView.input(for: try key("\u{19}", code: 48, .shift)), .key(key: .backTab))
        XCTAssertEqual(TerminalTextView.input(for: try key("c", code: 8, .control)), .control(character: "c"))
        XCTAssertNil(TerminalTextView.input(for: try key("c", code: 8, .command)), "the app's own shortcuts")
        XCTAssertNil(TerminalTextView.input(for: try key("y")), "text goes through the input method")
    }

    func testTypingReachesTheCommandAndNeverTheText() {
        let output = TerminalOutput()
        output.apply([reset(["Password:"])])
        let view = shown(output).textView
        var sent: [TerminalInput] = []
        view.send = { sent.append($0) }
        view.insertText("early", replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(sent, [], "it takes no keys yet")
        view.takesKeys = true
        view.setMarkedText("´", selectedRange: NSRange(), replacementRange: NSRange())
        view.insertText("é", replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertFalse(view.hasMarkedText())
        view.insertText("secret", replacementRange: NSRange(location: NSNotFound, length: 0))
        view.selectAll(nil)
        view.delete(nil)
        view.cut(nil)
        view.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
        XCTAssertEqual(sent, [.text(text: "é"), .text(text: "secret")])
        XCTAssertEqual(output.text.string, "Password:")
    }

    func testAPasteOfSeveralLinesAsksFirst() {
        let output = TerminalOutput()
        output.apply([reset(["$ "])])
        let view = shown(output).textView
        view.takesKeys = true
        view.pasteboard = NSPasteboard(name: NSPasteboard.Name("aitvaras-test-\(UUID().uuidString)"))
        defer { view.pasteboard.releaseGlobally() }
        var sent: [TerminalInput] = []
        var asked: [Int] = []
        view.send = { sent.append($0) }
        view.askPaste = { asked.append($1) }
        func paste(_ text: String) {
            view.pasteboard.clearContents()
            view.pasteboard.setString(text, forType: .string)
            view.paste(nil)
        }
        paste("ls\n")
        XCTAssertEqual(sent, [.paste(text: "ls")], "without the Return")
        paste("ls\nrm -r x\r\nend")
        XCTAssertEqual(asked, [3])
        XCTAssertEqual(sent.count, 1)
        // The same when another tool types it at once.
        view.insertText("ls\nrm -r x\n", replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(asked, [3, 2])
        XCTAssertEqual(sent.count, 1)
        view.insertText("pwd\r\n", replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(sent.last, .paste(text: "pwd"))
        output.apply([.takesPaste(takesPaste: true)])
        paste("a\nb")
        XCTAssertEqual(sent.last, .paste(text: "a\nb"))
        XCTAssertEqual(asked, [3, 2])
    }

    // MARK: Following

    func testItFollowsTheEndUntilTheUserScrollsBack() {
        let output = TerminalOutput()
        output.apply([reset((0..<100).map { "line \($0)" })])
        let view = shown(output)
        var atEnd: Bool { abs(view.contentView.bounds.maxY - view.textView.frame.height) < 1 }
        XCTAssertTrue(atEnd)
        output.apply([.lines(from: 100, lines: (0..<50).map { line("more \($0)") })])
        XCTAssertTrue(atEnd)
        view.contentView.scroll(to: NSPoint(x: 0, y: 40))
        XCTAssertFalse(view.follows)
        output.apply([.lines(from: 150, lines: [line("new")])])
        XCTAssertEqual(view.contentView.bounds.minY, 40)
        view.followEnd()
        XCTAssertTrue(atEnd)
    }

    func testItTellsHowManyCharactersFit() {
        let view = shown(TerminalOutput())
        var fits: [UInt16] = []
        view.resized = { fits = [$0, $1] }
        window?.setContentSize(NSSize(width: 600, height: 300))
        window?.layoutIfNeeded()
        XCTAssertEqual(fits, [
            UInt16((view.contentSize.width - 24) / TerminalStyles.cell.width),
            UInt16((view.contentSize.height - 16) / TerminalStyles.cell.height),
        ])
        // A full screen of rows fits without scrolling, so none is cut.
        let output = TerminalOutput()
        output.apply([reset(Array(repeating: "x", count: Int(fits[1])))])
        view.show(output)
        window?.layoutIfNeeded()
        XCTAssertLessThanOrEqual(view.textView.frame.height, view.contentSize.height + 0.5)
    }

    func testTheCaretIsWhereTheProgramPutsIt() throws {
        let output = TerminalOutput()
        let view = shown(output).textView
        let cell = TerminalStyles.cell
        func caret(_ lines: [String], _ line: UInt64, _ column: UInt16) throws -> NSPoint {
            output.apply([reset(lines, cursor: TerminalCursor(line: line, column: column))])
            let rect = try XCTUnwrap(view.caretRect())
            return NSPoint(
                x: (rect.minX - view.textContainerOrigin.x) / cell.width,
                y: (rect.minY - view.textContainerOrigin.y) / cell.height)
        }
        for (lines, line, column) in [
            (["ok? "], 0, 4), (["ab", "cd"], 0, 2), (["ab", "cd"], 1, 1), (["ab", ""], 1, 0), (["ab"], 0, 5),
            (["", "x"], 0, 0),
        ] as [([String], UInt64, UInt16)] {
            let point = try caret(lines, line, column)
            XCTAssertEqual(point.x, CGFloat(column), accuracy: 0.2, "\(lines) \(line) \(column)")
            XCTAssertEqual(point.y, CGFloat(line), accuracy: 0.3, "\(lines) \(line) \(column)")
        }
        output.apply([.cursor(cursor: nil)])
        XCTAssertNil(view.caretRect())
    }
}

/// Takes clicks like the front window, without taking the focus from
/// whoever works on this Mac.
private final class KeyWindow: NSWindow {
    override var isKeyWindow: Bool { true }
}
