import Darwin
import XCTest
@testable import AitvarasMacUI

/// The app's `main` is Swift, so SIGPIPE keeps its default until the core
/// opens: the first write to an agent CLI or MCP server that has exited
/// ended the app without a crash report (#542).
@MainActor
final class BrokenPipeTests: XCTestCase {
    /// Without the guard this test ends the whole test run with signal 13.
    func testAWriteToAClosedPipeIsAnErrorOnceTheCoreIsOpen() async throws {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-pipe-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        // As in the app: the test host may ignore the signal itself.
        signal(SIGPIPE, SIG_DFL)
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)

        var ends: [Int32] = [0, 0]
        XCTAssertEqual(pipe(&ends), 0)
        close(ends[0])
        let written = write(ends[1], "x", 1)
        let error = errno
        close(ends[1])
        XCTAssertEqual(written, -1)
        XCTAssertEqual(error, EPIPE)
        await session.close()
    }
}
