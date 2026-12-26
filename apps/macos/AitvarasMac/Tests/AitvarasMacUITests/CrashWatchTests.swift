import Darwin
import XCTest
@testable import AitvarasMacUI

/// Opening again after a crash: how a process ended, and when that leads to
/// a new start. The real processes here are only `sleep` and `sh`.
final class CrashWatchTests: XCTestCase {
    private func ending(of script: String, then act: @escaping @Sendable (pid_t) -> Void = { _ in }) throws -> CrashWatch.Ending? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", script]
        try process.run()
        let pid = process.processIdentifier
        // Only once it's being watched, so its end can't be missed.
        return CrashWatch.wait(for: pid) {
            act(pid)
            return true
        }
    }

    func testItSeesHowAProcessEnded() throws {
        XCTAssertEqual(try ending(of: "sleep 0.3; exit 0"), .exited(0))
        XCTAssertEqual(try ending(of: "sleep 0.3; exit 3"), .exited(3))
        for signal in [SIGSEGV, SIGABRT, SIGTRAP, SIGKILL, SIGTERM] {
            XCTAssertEqual(try ending(of: "exec sleep 20", then: { kill($0, signal) }), .signal(signal))
        }
    }

    /// The app is the watching process's parent, never its child, and macOS
    /// tells a child's ending more freely than another process's.
    func testItSeesHowAProcessEndedThatIsntItsChild() throws {
        let shell = Process()
        let output = Pipe()
        shell.executableURL = URL(fileURLWithPath: "/bin/sh")
        shell.arguments = ["-c", "sleep 20 >/dev/null & echo $!; wait"]
        shell.standardOutput = output
        try shell.run()
        let line = String(decoding: output.fileHandleForReading.availableData, as: UTF8.self)
        let pid = try XCTUnwrap(pid_t(line.trimmingCharacters(in: .whitespacesAndNewlines)))
        let ending = CrashWatch.wait(for: pid) {
            kill(pid, SIGSEGV)
            return true
        }
        XCTAssertEqual(ending, .signal(SIGSEGV))
        shell.waitUntilExit()
    }

    /// A process that is gone, or whose number belongs to another one by now.
    func testNothingIsKnownAboutTheWrongProcess() throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/true")
        try process.run()
        process.waitUntilExit()
        XCTAssertNil(CrashWatch.wait(for: process.processIdentifier))
        XCTAssertNil(CrashWatch.wait(for: getpid()) { false })
    }

    func testOnlyACrashOpensTheAppAgain() {
        func again(_ ending: CrashWatch.Ending) -> Bool {
            CrashWatch.Job(app: 42, startedWith: []).opensAgain(after: ending, lived: .seconds(5))
        }
        for signal in [SIGSEGV, SIGBUS, SIGILL, SIGTRAP, SIGABRT, SIGFPE, SIGPIPE] {
            XCTAssertTrue(again(.signal(signal)), "signal \(signal)")
        }
        XCTAssertTrue(again(.outOfMemory))
        XCTAssertTrue(again(.exited(1)))
        // Quit, Force Quit, logging out, `kill`, a closed terminal.
        XCTAssertFalse(again(.exited(0)))
        for signal in [SIGKILL, SIGTERM, SIGINT, SIGHUP] {
            XCTAssertFalse(again(.signal(signal)), "signal \(signal)")
        }
    }

    func testACrashRightAfterOpeningAgainDoesNotLoop() {
        func again(_ lived: Duration, _ wasOpenedAgain: Bool) -> Bool {
            CrashWatch.Job(app: 42, startedWith: wasOpenedAgain ? ["--opened-after-crash"] : [])
                .opensAgain(after: .signal(SIGSEGV), lived: lived)
        }
        XCTAssertTrue(again(.seconds(1), false), "the first crash, however early")
        XCTAssertFalse(again(.seconds(1), true))
        XCTAssertFalse(again(.seconds(599), true))
        XCTAssertTrue(again(.seconds(600), true))
    }

    /// The whole chain: `open` starts the app, the app its watching process.
    /// If the word got lost on the way, a crash at every start would loop.
    func testAnAppOpenedAgainTellsItsWatcher() throws {
        for isolated in [false, true] {
            let open = CrashWatch.openArguments(URL(fileURLWithPath: "/Example.app"), isolated: isolated)
            let split = try XCTUnwrap(open.firstIndex(of: "--args"))
            let app = ["/Example.app/Contents/MacOS/Example"] + open[(split + 1)...]
            XCTAssertNil(CrashWatch.Job(arguments: app), "the app itself watches nothing")
            let watcher = ["Example"] + CrashWatch.Job(app: 42, startedWith: app).arguments
            let job = try XCTUnwrap(CrashWatch.Job(arguments: watcher))
            XCTAssertEqual(job.app, 42)
            XCTAssertTrue(job.wasOpenedAgain)
        }
        let first = ["Example"] + CrashWatch.Job(app: 42, startedWith: ["Example"]).arguments
        XCTAssertEqual(CrashWatch.Job(arguments: first)?.wasOpenedAgain, false)
        XCTAssertNil(CrashWatch.Job(arguments: ["Example", "--watch", "nonsense"]))
    }

    func testTheNextStartHearsOfACrashOnce() throws {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-crash-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        XCTAssertFalse(CrashRecord.take(in: directory))
        CrashRecord.write(in: directory)
        CrashRecord.write(in: directory)
        XCTAssertTrue(CrashRecord.take(in: directory))
        XCTAssertFalse(CrashRecord.take(in: directory))
    }

    /// Tests run outside an app bundle, where nothing may be started.
    func testNothingWatchesOutsideAnAppBundle() {
        XCTAssertNil(CrashWatch.start())
    }
}
