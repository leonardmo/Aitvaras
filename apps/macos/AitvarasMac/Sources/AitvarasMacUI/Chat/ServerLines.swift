import AitvarasCore
import AitvarasTokens
import SwiftUI

/// On top of the editor while the chat may work on the user's servers: one
/// quiet line each, with End (composer.md, "Servers").
struct ServerLines: View {
    let servers: [ChatServer]
    let end: (String) -> Void

    var body: some View {
        ForEach(servers, id: \.name) { server in
            HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
                Image(systemName: "server.rack").accessibilityHidden(true)
                Text(verbatim: Self.words(server)).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                Button("End") { end(server.name) }
                    .buttonStyle(.aitvaras(.plain, size: .sm))
                    .accessibilityLabel("End the work on \(server.name)")
            }
            .font(.aitvaras(.footnote))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
    }

    static func words(_ server: ChatServer) -> String {
        "\(RequestContent.visible(server.name)): \(server.changes ? "look and change" : "only look")"
    }
}
