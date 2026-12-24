import AitvarasCore
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class AttachmentTests: XCTestCase {
    private func view(
        _ kind: AttachmentKind, name: String = "plan.pdf", type: String = "application/pdf", bytes: UInt64 = 2_100_000,
        path: String? = "/tmp/x", sent: (UInt32, UInt32)? = nil
    ) -> AttachmentView {
        AttachmentView(
            id: "a1", name: name, kind: kind, mediaType: type, bytes: bytes, width: nil, height: nil, path: path,
            sentWidth: sent?.0, sentHeight: sent?.1)
    }

    // MARK: Tiles

    func testAFileSaysItsKindAndSize() {
        let tile = AttachmentTileModel(view(.pdf))
        XCTAssertEqual(tile.detail, "PDF, " + UInt64(2_100_000).formatted(.byteCount(style: .file)))
        XCTAssertNil(tile.picture, "only pictures are thumbnails")
        XCTAssertTrue(AttachmentTileModel(view(.file, type: "text/csv", bytes: 900)).detail.hasPrefix("CSV, "))
        XCTAssertTrue(AttachmentTileModel(view(.file, type: "text/plain", bytes: 6)).detail.hasPrefix("TXT, "))
        XCTAssertTrue(AttachmentTileModel(view(.file, type: "x-made/up", bytes: 6)).detail.hasPrefix("UP, "))
    }

    func testAPictureIsAThumbnailAndSaysHowItWasSent() {
        let tile = AttachmentTileModel(view(.image, type: "image/png", path: "/tmp/shot.png", sent: (1288, 804)))
        XCTAssertEqual(tile.picture, "/tmp/shot.png")
        XCTAssertEqual(tile.note, "Sent scaled to 1288 × 804")
    }

    func testInACopyOfAChatTheFileStaysOnItsDevice() {
        let tile = AttachmentTileModel(view(.image, path: nil), owner: "Home server")
        XCTAssertEqual(tile.detail, "On Home server")
        XCTAssertNil(tile.picture)
    }

    func testAStagedTileKeepsTheComposersID() {
        var staged = StagedAttachment(name: "big.mov", state: .refused("240 MB is too big. The limit is 100 MB."))
        var tile = AttachmentTileModel(staged)
        XCTAssertEqual(tile.id, staged.id.uuidString)
        XCTAssertTrue(tile.refused)
        XCTAssertEqual(tile.detail, "240 MB is too big. The limit is 100 MB.")
        staged.state = .ready(view(.pdf))
        tile = AttachmentTileModel(staged)
        XCTAssertEqual(tile.id, staged.id.uuidString, "removing it finds it")
        XCTAssertFalse(tile.refused)
    }

    // MARK: Sent bubble

    func testTheBubbleShowsItsFilesAboveTheText() {
        let item = TranscriptItem.user(text: "The chart is cut off", accepted: true, attachments: [view(.pdf)])
        let layout = TranscriptLayouts.layout(item, actions: TranscriptActions())
        guard case .attachments(let tiles, _) = layout.parts.first, case .text = layout.parts.last else {
            return XCTFail("files, then text")
        }
        XCTAssertEqual(tiles.map(\.name), ["plan.pdf"])
        let plain = TranscriptLayouts.layout(
            .user(text: "The chart is cut off", accepted: true, attachments: []), actions: TranscriptActions())
        XCTAssertGreaterThan(
            layout.height(width: 700), plain.height(width: 700) + AttachmentTiles.size - 1, "the tiles take room")
    }

    func testAMessageCanBeOnlyFiles() {
        let layout = TranscriptLayouts.layout(
            .user(text: "", accepted: true, attachments: [view(.pdf)]), actions: TranscriptActions())
        XCTAssertEqual(layout.parts.count, 1)
    }

    func testTilesWrapWhenNarrow() {
        let tiles = (0..<6).map { index in
            AttachmentTileModel(id: "\(index)", name: "s\(index).png", detail: "PNG", symbol: "photo", picture: "/x")
        }
        let one = RowLayout.attachmentsSize(tiles, width: 1000)
        let narrow = RowLayout.attachmentsSize(tiles, width: 150)
        XCTAssertEqual(one.height, AttachmentTiles.size)
        XCTAssertEqual(narrow.height, 3 * AttachmentTiles.size + 2 * AttachmentTiles.spacing)
    }

    // MARK: Paste

    func testPastedPicturesAndFilesBecomeAttachmentsAndTextStaysText() {
        var pictures = 0
        var files: [URL] = []
        let editor = ComposerEditor(
            text: .constant(""), focusRequest: 0, submit: {},
            pasteFiles: { files += $0; return true }, pastePicture: { _ in pictures += 1; return true })
        let coordinator = editor.makeCoordinator()
        let board = NSPasteboard(name: NSPasteboard.Name("aitvaras-test-\(UUID().uuidString)"))
        defer { board.releaseGlobally() }

        board.clearContents()
        board.setData(Data([0x89, 0x50, 0x4E, 0x47]), forType: .png)
        XCTAssertTrue(coordinator.paste(from: board))
        XCTAssertEqual(pictures, 1)

        board.clearContents()
        board.writeObjects([URL(filePath: "/tmp/report.pdf") as NSURL])
        XCTAssertTrue(coordinator.paste(from: board))
        XCTAssertEqual(files.map(\.lastPathComponent), ["report.pdf"])

        board.clearContents()
        board.setString("just text", forType: .string)
        XCTAssertFalse(coordinator.paste(from: board), "the text view pastes it")
        XCTAssertEqual(pictures, 1)
    }

    // MARK: Staging, against the real core

    func testStagingCopiesAFileAndRefusesWhatItCantRead() async throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-attach-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        _ = await session.firstContent(within: .seconds(10))

        // Outside Aitvaras's state, which agents may never read.
        let files = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-files-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: files, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: files) }
        let note = files.appendingPathComponent("notes.txt")
        try Data("hello".utf8).write(to: note)
        // Claims to be HEIC, but isn't a picture.
        let heic = files.appendingPathComponent("IMG_1.HEIC")
        try Data([0, 0, 0, 24, 0x66, 0x74, 0x79, 0x70, 0x68, 0x65, 0x69, 0x63, 1, 2, 3, 4]).write(to: heic)
        session.attach(files: [note, heic, files.appendingPathComponent("missing.txt")], to: session.draft)
        XCTAssertEqual(session.draft.staged.map(\.name), ["notes.txt", "IMG_1.HEIC", "missing.txt"])

        let deadline = ContinuousClock.now + .seconds(20)
        while session.draft.staged.contains(where: { $0.state == .staging }), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        if case .refused(let reason) = session.draft.staged[0].state { XCTFail("refused: \(reason)") }
        let ready = try XCTUnwrap(session.draft.staged[0].core)
        XCTAssertEqual(ready.name, "notes.txt")
        let copy = try XCTUnwrap(ready.path)
        XCTAssertNotEqual(copy, note.path, "it's a copy")
        guard case .refused(let reason) = session.draft.staged[1].state else { return XCTFail("broken HEIC") }
        XCTAssertEqual(reason, "IMG_1.HEIC is a HEIC picture that can't be read.")
        guard case .refused = session.draft.staged[2].state else { return XCTFail("missing file") }

        session.removeStaged(session.draft.staged[0].id)
        XCTAssertEqual(session.draft.staged.count, 2)
        while FileManager.default.fileExists(atPath: copy), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy), "taking it off removes the copy")
        await session.close()
    }
}
