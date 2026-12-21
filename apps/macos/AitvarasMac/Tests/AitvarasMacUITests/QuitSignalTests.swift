import Darwin
import XCTest
@testable import AitvarasMacUI

/// The app quits like ⌘Q on SIGTERM (make install-mac quits it that way).
/// SIGUSR1 and SIGUSR2 stand in for SIGTERM, which would end the test run
/// if the source missed it. They go to the process, as `kill -TERM` does
/// (`raise` sends to the thread, which a dispatch source doesn't see).
@MainActor
final class QuitSignalTests: XCTestCase {
    /// The signal reaches the action on the main thread, every time,
    /// instead of ending the process.
    func testTheSignalRunsTheActionInsteadOfEndingTheProcess() {
        let first = expectation(description: "first signal")
        let second = expectation(description: "second signal")
        var count = 0
        QuitSignal.install(SIGUSR2) {
            MainActor.assertIsolated()
            count += 1
            if count == 1 { first.fulfill() }
            if count == 2 { second.fulfill() }
        }
        kill(getpid(), SIGUSR2)
        wait(for: [first], timeout: 5)
        kill(getpid(), SIGUSR2)
        wait(for: [second], timeout: 5)
        XCTAssertEqual(count, 2)
    }

    /// Programs the app starts get the signal's default back: an ignored
    /// signal would stay ignored in agent CLIs and every command they run,
    /// so `kill -TERM` couldn't stop them. Spawned without resetting
    /// signals, as the core's sandbox spawn does.
    func testProgramsTheAppStartsKeepTheDefault() throws {
        QuitSignal.install(SIGUSR2) {}
        let script = "sleep 5 & p=$!; kill -USR2 $p; sleep 0.5; ! kill -0 $p 2>/dev/null"
        var pid: pid_t = 0
        let args = ["/bin/bash", "-c", script]
        var argv: [UnsafeMutablePointer<CChar>?] = args.map { strdup($0) } + [nil]
        defer { argv.forEach { free($0) } }
        XCTAssertEqual(posix_spawn(&pid, "/bin/bash", nil, nil, &argv, environ), 0)
        var status: Int32 = 0
        XCTAssertEqual(waitpid(pid, &status, 0), pid)
        XCTAssertEqual(status, 0, "a program the app started ignored the signal")
    }

    /// `terminate` waits in a nested run loop until the session has closed
    /// on the main actor. Run from inside a main-queue block, that wait
    /// never ends: the app hung on SIGTERM. The action here waits the same
    /// way for main-actor work (in the default mode: without a running
    /// NSApplication the modal mode doesn't serve the main queue at all; a
    /// main-queue block blocks it in every mode).
    func testTheActionCanWaitForMainQueueWorkAsTerminateDoes() {
        let done = expectation(description: "the nested wait ended")
        var closed = false
        QuitSignal.install(SIGUSR1) {
            Task { @MainActor in closed = true }
            let limit = Date().addingTimeInterval(3)
            while !closed && Date() < limit {
                RunLoop.current.run(mode: .default, before: Date().addingTimeInterval(0.05))
            }
            done.fulfill()
        }
        kill(getpid(), SIGUSR1)
        wait(for: [done], timeout: 10)
        XCTAssertTrue(closed, "main-actor work couldn't run while the action waited")
    }
}
