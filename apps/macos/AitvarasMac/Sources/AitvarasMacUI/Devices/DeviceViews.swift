import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// One paired device: its status and, while it's online, its page.
struct DeviceSection: View {
    let session: AppSession
    let device: PairedDevice
    let unpair: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: device.symbol)
                Text(device.name)
                    .font(.system(size: AitvarasTokens.Text.headline, weight: .semibold))
                LinkBadge(row: device.row)
                Spacer()
                if let version = device.row.appVersion {
                    Text(version)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                Menu {
                    Button("Unpair…", role: .destructive, action: unpair)
                } label: {
                    Image(systemName: "ellipsis")
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
            }
            if device.row.link == .updateNeeded {
                VersionMismatch(name: device.name, theirsIsNewer: device.row.newer, updateThisMac: session.showOwnUpdate)
            } else if device.row.unread {
                OwnUpdateLine(text: device.row.unreadNotice + ".", updateThisMac: session.showOwnUpdate)
            }
            if device.isOnline, let details = device.details {
                UpdateLine(update: details.update)
            }
            // Other waiting cards from this device (a folder or a tool).
            let cards = device.waitingCards.filter { card in
                !device.loginCards.values.contains(card.id)
            }
            ForEach(cards, id: \.id) { card in
                ApprovalCardBox(card: PlacedCard(place: .device(device.id), card: card, deviceName: device.name), session: session)
            }
        }
        .padding(AitvarasTokens.Space.lg)
        .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg))
    }
}

private struct LinkBadge: View {
    let row: DeviceRow

    var body: some View {
        let color: Color = switch row.link {
        case .online: AitvarasTokens.Color.State.finished
        case .offline: AitvarasTokens.Color.Text.tertiary
        case .connecting: AitvarasTokens.Color.Text.secondary
        case .updateNeeded: AitvarasTokens.Color.State.needsYou
        }
        Text(row.status)
            .font(.system(size: AitvarasTokens.Text.footnote, weight: .medium))
            .foregroundStyle(color)
    }
}

/// Another major version: nothing syncs until one side is updated (D9).
private struct VersionMismatch: View {
    let name: String
    let theirsIsNewer: Bool
    let updateThisMac: () -> Void

    var body: some View {
        if theirsIsNewer {
            OwnUpdateLine(
                text: "\(name) runs a newer version. Update this Mac to sync with it.", updateThisMac: updateThisMac)
        } else {
            Label("\(name) runs an older version and syncs nothing until it's updated there.", systemImage: "exclamationmark.triangle")
        }
    }
}

private struct OwnUpdateLine: View {
    let text: String
    let updateThisMac: () -> Void

    var body: some View {
        HStack {
            Label(text, systemImage: "arrow.down.circle")
            Spacer()
            Button("Update This Mac…", action: updateThisMac)
        }
    }
}

private struct UpdateLine: View {
    let update: DeviceUpdate

    var body: some View {
        switch update {
        case .upToDate:
            EmptyView()
        case .available(let version):
            Label("Version \(version) is available.", systemImage: "arrow.down.circle")
        case .availableManual(let version, let command):
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                Label("Version \(version) is available. Update it with:", systemImage: "arrow.down.circle")
                Text(command)
                    .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                    .textSelection(.enabled)
            }
        case .unsupported(let reason):
            Text(reason)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
    }
}

extension DeviceRow {
    /// How it's reached. A device this Mac can't reach itself still syncs,
    /// through the server.
    var status: String {
        switch link {
        case .online: "Online"
        case .offline: syncsThrough.map { "Syncs through \($0)" } ?? "Offline"
        case .connecting: "Connecting…"
        case .updateNeeded: "Needs an update"
        }
    }

    /// Which side has to update, while the two versions can't sync.
    var updateNotice: String {
        newer ? "This Mac needs an update to sync with \(name)" : "\(name) needs an update"
    }

    /// It sends something this version can't read.
    var unreadNotice: String { "Update this Mac to see everything from \(name)" }

    /// Said above the message box of a chat that is there only in part.
    func unreadNote(_ chat: String) -> String? {
        unreadChats.contains(chat) ? "Update this Mac to see all of this chat." : nil
    }

    /// What a chat there that hasn't loaded yet waits for.
    func loading(_ reach: DeviceReach, chat: String = "") -> String {
        guard let away = awayNote(reach) else {
            return unreadChats.contains(chat) ? "Update this Mac to see this chat." : "Getting the chat from \(name)…"
        }
        return link == .offline ? "\(name) can't be reached now. The chat comes when it's back." : away.asSentence
    }

    /// Why this Mac sees nothing new of it: "Home server is offline".
    func awayNote(_ reach: DeviceReach) -> String? {
        switch (reach, link) {
        case (.current, _): nil
        case (.notAllowed, _): "\(name) doesn't allow this Mac"
        case (.offline, .connecting): "Connecting to \(name)…"
        case (.offline, .updateNeeded): updateNotice
        case (.offline, _): "\(name) is offline"
        }
    }

    func named(_ name: String) -> DeviceRow {
        var row = self
        row.name = name
        return row
    }

    /// The line of a copy of its chat.
    func copyNote(_ reach: DeviceReach) -> String {
        "A copy. " + (awayNote(reach)?.asSentence ?? "\(name) runs this chat.")
    }

    /// Why its settings can't be changed here now.
    var outOfReach: String {
        syncsThrough.map {
            "This Mac can't reach \(name) itself; they sync through \($0). Change its settings on \(name)."
        } ?? "\(name) is offline. Its settings can be changed when it's back."
    }
}

private extension String {
    var asSentence: String { hasSuffix("…") ? self : self + "." }
}
