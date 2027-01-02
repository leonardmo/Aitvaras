import AitvarasCore
import AitvarasTokens
import SwiftUI

/// A device that waits for the user's OK, seen from every side.
struct DevicesSection: View {
    var body: some View {
        VStack(spacing: 14) {
            card(canApprove: true)
            card(canApprove: false)
            OwnStateBox(state: .waiting(on: ["Laptop", "Phone"], code: "7KQM-X4TD"))
            OwnStateBox(state: .removed(by: "Phone"))
            GallerySample.accessRows(.canAsk)
            GallerySample.accessRows(.waits(askedMs: 1))
            GallerySample.accessCard()
            GallerySample.files(GallerySample.arrivedFiles)
            GallerySample.files(GallerySample.waitingFiles)
        }
    }

    private func card(canApprove: Bool) -> some View {
        JoinCardView(
            device: WaitingDevice(
                id: "", name: "Tablet", hasScreen: true, code: "7KQM-X4TD", introducedBy: "Home server",
                canApprove: canApprove, approveOn: canApprove ? ["This Mac", "Phone"] : ["Phone"]),
            inputs: CardInputs(), turnDown: {}, letIn: {})
    }
}

/// "May use this device": the Mac that asks, and the card where the user
/// answers.
extension GallerySample {
    static func accessRows(_ ask: AccessAsk?, allowOn: [String] = ["Phone"]) -> some View {
        let rows = [
            AccessRow(
                device: "me", name: "Mac", allowed: false, canAllow: false, code: "7KQM-X4TD", allowOn: allowOn, ask: ask),
            AccessRow(device: "phone", name: "Phone", allowed: true, canAllow: false),
        ]
        return AccessRows(
            title: "May use Home server",
            lines: accessLines(rows: rows, me: "me", thisDevice: "Mac", host: "Home server"),
            set: { _, _ in }, ask: {})
    }

    static func accessCard(sameName: Bool = false) -> some View {
        let row = AccessRow(
            device: "me", name: "Laptop", allowed: false, canAllow: true, code: "7KQM-X4TD", sameName: sameName,
            ask: .waits(askedMs: 1))
        return AccessAskCardView(
            card: accessAskCard(row: row, thisDevice: "Mac", host: "Home server"), inputs: CardInputs(), answer: { _ in })
    }
}

/// "Files between devices", in the core's words.
extension GallerySample {
    static let arrivedFiles = [
        file("Report.pdf", "From Home server, chat “Garden” · 2.1 MB", .new, note: "The version with the new chart"),
        file("plan.png", "From Phone · 840 KB", .opened),
    ]
    static let waitingFiles = [
        file("garden.apk", "Waits for Phone · 12 MB", .waiting),
        file("data.csv", "Home server doesn't have enough space. · 310 MB", .stuck),
    ]

    private static func file(_ name: String, _ line: String, _ state: FileState, note: String? = nil) -> PlacedFile {
        PlacedFile(
            row: FileRow(id: name, device: "a", name: name, line: line, note: note, atMs: 1_798_700_000_000, state: state),
            here: true)
    }

    static func files(_ files: [PlacedFile]) -> some View {
        SettingsGroup(title: "Files") {
            ForEach(files) { FileRowView(file: $0, open: {}, retry: {}, delete: {}, reveal: {}) }
        }
    }
}
