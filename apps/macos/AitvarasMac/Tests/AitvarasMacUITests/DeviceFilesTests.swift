import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Files between devices (D51) on the Mac: what a page shows, and where a
/// pressed notification leads. Sending and receiving is the core's
/// (`device_files` suite).
@MainActor
final class DeviceFilesTests: XCTestCase {
    private func row(_ id: String, _ device: String, _ state: FileState) -> FileRow {
        FileRow(id: id, device: device, name: id, line: "", note: nil, atMs: 0, state: state)
    }

    func testAPageShowsItsDevicesFilesAndWhatWaitsForIt() {
        let mine = [row("out", "server", .stuck), row("other", "phone", .waiting), row("in", "server", .new)]
        let theirs = [row("there", "mac", .opened)]
        func ids(_ place: Place) -> [String] { PlacedFile.on(place, mine: mine, theirs: theirs).map(\.row.id) }
        XCTAssertEqual(ids(.mac), ["out", "other", "in"])
        XCTAssertEqual(ids(.device("server")), ["out", "there"])
        XCTAssertEqual(PlacedFile.on(.device("server"), mine: mine, theirs: theirs).map(\.here), [true, false])
    }

    func testANotificationNamesItsFile() {
        let id = "0B5E2F3C-0000-4000-8000-000000000001"
        XCTAssertEqual(FileNotice(id: "file-ab12-\(id)")?.device, "ab12")
        XCTAssertEqual(FileNotice(id: "file-ab12-\(id)")?.file, id)
        for other in ["device-waiting-x", "file-", "file-ab12", "update", "chat-file-x"] { XCTAssertNil(FileNotice(id: other)) }
    }

    /// The press started the app: there is no window yet.
    func testAPressBeforeTheWindowIsKept() throws {
        let notifier = MacNotifier(enabled: false)
        let file = try XCTUnwrap(FileNotice(id: "file-ab12-x"))
        notifier.press(file)
        var opened: [FileNotice] = []
        notifier.openFile = { opened.append($0) }
        XCTAssertEqual(opened, [file])
        notifier.openFile = { opened.append($0) }
        XCTAssertEqual(opened, [file], "only once")
    }

    /// One that was deleted before the press leads to this Mac's page and
    /// says so.
    func testAFileThatIsGoneLeadsToThisMacsPage() async throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-files-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false, userCheck: TestUserCheck())
        let device = String(repeating: "ab", count: 32)
        session.open(file: try XCTUnwrap(FileNotice(id: "file-\(device)-\(UUID().uuidString.lowercased())")))
        let deadline = ContinuousClock.now + .seconds(20)
        while session.lastError == nil, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertNotNil(session.lastError)
        XCTAssertNil(session.filePreview)
        XCTAssertEqual(session.selection, .settings)
        XCTAssertEqual(session.settings.location, .thisMac)
        await session.close()
    }
}
