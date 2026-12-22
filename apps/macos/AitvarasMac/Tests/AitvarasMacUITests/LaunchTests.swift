import AitvarasCore
import SQLite3
import XCTest
@testable import AitvarasMacUI

/// Opening the app's data with the real core: backups, refusals, and what
/// the user is told.
@MainActor
final class LaunchTests: XCTestCase {
    private var directory: URL!
    private var database: URL { directory.appendingPathComponent("core.sqlite") }
    private var backups: URL { directory.appendingPathComponent("backups", isDirectory: true) }

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-launch-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func open() async throws -> AppSession {
        try await AppSession.open(
            database: database, notifier: MacNotifier(enabled: false), agentsEnabled: false)
    }

    private func problem() async -> LaunchProblem? {
        do {
            await (try open()).close()
            return nil
        } catch {
            return LaunchProblem(error)
        }
    }

    private func sql(_ statement: String) {
        var handle: OpaquePointer?
        XCTAssertEqual(sqlite3_open(database.path, &handle), SQLITE_OK)
        XCTAssertEqual(sqlite3_exec(handle, statement, nil, nil, nil), SQLITE_OK)
        sqlite3_close(handle)
    }

    func testAFailedUpdateRestoresTheDataAndOffersTheBackups() async throws {
        // Version 1 of something else: the next migration fails on it.
        sql("CREATE TABLE chats (mine TEXT); PRAGMA user_version = 1;")
        let before = try Data(contentsOf: database)
        let problem = await problem()
        XCTAssertEqual(problem?.title, "Aitvaras couldn't update your data")
        XCTAssertEqual(
            problem?.text.contains("so it was restored from the backup"), true,
            "the core's own words: restoring can fail too")
        XCTAssertEqual(problem?.detail?.isEmpty, false, "what failed, for the code well")
        XCTAssertEqual(problem?.backups?.standardizedFileURL.path, backups.standardizedFileURL.path)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: backups.path).count, 1)
        XCTAssertEqual(try Data(contentsOf: database).count, before.count)
    }

    func testNewerDataIsLeftAlone() async throws {
        sql("CREATE TABLE future (x TEXT); PRAGMA user_version = 999;")
        let before = try Data(contentsOf: database)
        let problem = await problem()
        XCTAssertEqual(problem?.title, "Your data is from a newer version")
        XCTAssertNil(problem?.backups)
        XCTAssertEqual(try Data(contentsOf: database), before)
    }

    func testNoBackupMeansNoUpdate() async throws {
        sql("CREATE TABLE chats (mine TEXT); PRAGMA user_version = 1;")
        try Data().write(to: backups)
        let before = try Data(contentsOf: database)
        let problem = await problem()
        XCTAssertEqual(problem?.title, "Aitvaras couldn't back up your data")
        XCTAssertNil(problem?.backups)
        XCTAssertEqual(try Data(contentsOf: database), before)
    }

    func testASecondCopyIsRefusedUntilTheFirstCloses() async throws {
        let first = try await open()
        let refused = await problem()
        XCTAssertEqual(refused?.title, "Aitvaras is open already")
        await first.close()
        let after = await problem()
        XCTAssertNil(after)
    }

    func testTheUpdateNoticeShowsOnlyForAnUpdate() async throws {
        sql("CREATE TABLE chats (mine TEXT); PRAGMA user_version = 1;")
        let notice = UpdateNotice(database: database, after: .zero)
        let deadline = ContinuousClock.now + .seconds(10)
        while notice.window == nil, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(2))
        }
        XCTAssertEqual(notice.window?.isVisible, true)
        XCTAssertGreaterThan(notice.window?.frame.width ?? 0, 150, "the text fits")
        notice.close()
        XCTAssertNil(notice.window)
    }
}
