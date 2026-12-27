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
