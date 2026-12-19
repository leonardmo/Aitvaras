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
