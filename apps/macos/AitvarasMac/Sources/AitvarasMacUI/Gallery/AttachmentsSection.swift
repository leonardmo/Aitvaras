import AitvarasTokens
import SwiftUI

/// Files in the composer and in a sent message.
struct AttachmentsSection: View {
    private let shot = AttachmentTileModel(
        id: "1", name: "Screenshot.png", detail: "PNG · 412 KB", symbol: "photo", picture: "/nonexistent/shot.png")
    private let plan = AttachmentTileModel(id: "2", name: "planting-plan.pdf", detail: "PDF · 2.1 MB", symbol: "doc.richtext")
    private var adding: AttachmentTileModel {
        var tile = AttachmentTileModel(id: "3", name: "notes.txt", detail: "Adding…", symbol: "doc")
        tile.busy = true
        return tile
    }
    private var big: AttachmentTileModel {
        var tile = AttachmentTileModel(
            id: "4", name: "recording.mov", detail: "240 MB is too big. The limit is 100 MB.",
            symbol: "exclamationmark.triangle.fill")
        tile.refused = true
        return tile
    }

    var body: some View {
        sample("In the composer: a picture, a file, one being added, one refused") {
            AttachmentTiles(tiles: [shot, plan, adding, big], remove: { _ in })
                .padding(.top, AitvarasTokens.Space.xs)
        }
        sample("Sent, and in a copy of a chat") {
            VStack(alignment: .trailing, spacing: AitvarasTokens.Space.sm) {
                bubble {
                    AttachmentTiles(tiles: [shot, plan])
                    Text("The chart is cut off on the right")
                }
                bubble {
                    AttachmentTiles(tiles: [
                        AttachmentTileModel(id: "5", name: "Screenshot.png", detail: "On Home server", symbol: "photo")
                    ])
                }
            }
            .frame(width: 520, alignment: .trailing)
        }
        sample("While a file is dragged over the chat") {
            DropToAttach().frame(width: 520, height: 120)
        }
    }

    private func bubble(@ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.s) { content() }
            .font(.system(size: AitvarasTokens.Chat.size))
            .padding(.horizontal, AitvarasTokens.Space.md)
            .padding(.vertical, AitvarasTokens.Space.sm)
            .background(
                AitvarasTokens.Color.Surface.userBubble,
                in: .rect(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous))
    }

    private func sample(_ caption: String, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text(caption)
                .font(.system(size: AitvarasTokens.Text.caption))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            content()
        }
    }
}
