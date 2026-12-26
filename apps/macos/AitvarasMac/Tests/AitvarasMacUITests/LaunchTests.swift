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
        let launch = LaunchWindow()
        let notice = UpdateNotice(database: database, in: launch, after: .zero)
        try await until("the notice") { launch.window != nil }
        XCTAssertEqual(launch.window?.isVisible, true)
        XCTAssertGreaterThan(launch.window?.frame.width ?? 0, 150, "the text fits")
        notice.cancel()
        launch.close()
        XCTAssertNil(launch.window)
    }

    /// A failed update is on screen by then.
    func testACancelledNoticeNeverCoversAProblem() async throws {
        sql("CREATE TABLE chats (mine TEXT); PRAGMA user_version = 1;")
        let launch = LaunchWindow()
        let notice = UpdateNotice(database: database, in: launch, after: .milliseconds(50))
        notice.cancel()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(launch.window)
    }

    func testTheCausesAreDetailsNotPartOfTheSentence() {
        let failed = LaunchProblem(OpenError.Failed(message: "Aitvaras can't read its data.\n\nfile is not a database"))
        XCTAssertEqual(failed.text, "Aitvaras can't read its data.")
        XCTAssertEqual(failed.detail, "file is not a database")
        let backup = LaunchProblem(OpenError.NoBackup(message: "No backup.\n\ndisk I/O error"))
        XCTAssertEqual(backup.text, "No backup.")
        XCTAssertEqual(backup.detail, "disk I/O error")
    }

    /// Only a newer version helps with newer data.
    func testEveryProblemButNewerDataCanBeTriedAgain() {
        XCTAssertFalse(LaunchProblem(OpenError.NewerData(message: "")).canTryAgain)
        for error in [
            OpenError.AlreadyRunning(message: ""), .NoBackup(message: ""), .Failed(message: ""),
            .UpdateFailed(message: "", backups: "/backups"),
        ] {
            XCTAssertTrue(LaunchProblem(error).canTryAgain, "\(error)")
        }
    }

    /// The whole way: a file that isn't a database, Try Again with nothing
    /// changed, and Try Again once it's gone.
    func testAFailedStartWaitsAndTriesAgainUntilItWorks() async throws {
        try Data("not a database, long enough to have a header".utf8).write(to: database)
        let launch = LaunchWindow(tryingShows: .milliseconds(20))
        var tries = 0
        let opening = Task {
            await launch.open {
                tries += 1
                return try await self.open()
            }
        }
        try await until("the first problem") { launch.isAsking }
        XCTAssertEqual(tries, 1)
        XCTAssertEqual(launch.window?.isVisible, true)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(tries, 1, "tried again without the user")

        launch.answer(.tryAgain)
        launch.answer(.tryAgain) // a double click is one answer
        try await until("the second problem") { tries == 2 && launch.isAsking }

        try FileManager.default.removeItem(at: database)
        launch.answer(.tryAgain)
        let opened = await opening.value
        let session = try XCTUnwrap(opened)
        XCTAssertEqual(tries, 3)
        await session.close()
        launch.close()
    }

    func testQuitEndsTheTries() async throws {
        struct Broken: Error {}
        let launch = LaunchWindow()
        let opening = Task { await launch.open { () async throws -> Int in throw Broken() } }
        try await until("the problem") { launch.isAsking }
        launch.answer(.quit)
        let opened = await opening.value
        XCTAssertNil(opened)
        launch.close()
    }

    private func until(_ what: String, _ done: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !done() {
            guard ContinuousClock.now < deadline else { return XCTFail("timed out: \(what)") }
            try await Task.sleep(for: .milliseconds(2))
        }
    }
}
