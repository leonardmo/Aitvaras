import AitvarasCore
import AitvarasTokens
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// What the user reads about the Keychain question (D32): the Update card,
/// with the core's own text, and the explanation just before the read.
@MainActor
final class KeychainTextSnapshotTests: XCTestCase {
    func testTheUpdateCardLooksAsBefore() async throws {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-card-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        let updates = UpdatesModel(core: session.core, bundle: Bundle(for: Self.self), enabled: false)
        for (asks, name) in [(false, "update-card"), (true, "update-card-keychain")] {
            let cards = CardCatcher()
            let core = session.core
            let update = Task { try await core.updateApp(
                app: "Aitvaras", running: "0.1.0", offered: "0.2.0", keychainAsks: asks,
                installer: NothingInstaller(), listener: cards) }
            let (id, summary) = try await cards.next()
            XCTAssertEqual(
                summary.hasSuffix(
                    " After updating, enter your Mac password once and choose Always Allow, so the new version can open your saved keys."),
                asks, summary)
            updates.showForTesting(card: .init(id: id, summary: summary))
            for dark in [false, true] {
                try Snapshots.check(
                    UpdateSection(updates: updates)
                        .padding(AitvarasTokens.Space.lg)
                        .background(AitvarasTokens.Color.Surface.content),
                    name: name, width: 560, dark: dark)
            }
            try await core.deny(cardId: id, reason: nil)
            _ = try await update.value
        }
        await session.close()
    }

    func testTheKeychainDialogLooksAsBefore() throws {
        for (notice, name) in [
            (DeviceKeyNotice.macOSWillAsk, "device-key-asks"),
            (.failed("The question for your login password was cancelled, so this Mac can't reach your other devices."),
             "device-key-failed"),
        ] {
            for dark in [false, true] {
                try Snapshots.check(
                    DeviceKeyDialog(notice: notice, proceed: {}, later: {})
                        .background(AitvarasTokens.Color.Surface.content),
                    name: name, width: 420, dark: dark)
            }
        }
    }
}

private final class NothingInstaller: AppInstaller, @unchecked Sendable {
    func install(version: String) -> String? { "not in a test" }
}
