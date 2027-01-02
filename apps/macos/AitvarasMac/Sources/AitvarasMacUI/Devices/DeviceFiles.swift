import AitvarasCore
import AitvarasTokens
import AppKit
import Observation
import SwiftUI

/// The files of one device (D51): what waits to go out, then what arrived.
@MainActor
@Observable
public final class DeviceFiles {
    public private(set) var rows: [FileRow] = []
    /// One is on its way here.
    private(set) var arriving = false

    func apply(_ patches: [FilesPatch]) {
        for case .reset(let files, let arriving) in patches {
            rows = files
            self.arriving = arriving
        }
    }
}

/// The notification about a file that arrived: its ID names the file.
struct FileNotice: Hashable {
    let device: String
    let file: String

    init?(id: String) {
        let parts = id.split(separator: "-", maxSplits: 2).map(String.init)
        guard parts.count == 3, parts[0] == "file" else { return nil }
        (device, file) = (parts[1], parts[2])
    }
}

extension AppSession {
    /// Opens a file that arrived in Quick Look. One that is gone by then leads
    /// to this Mac's page.
    func open(file notice: FileNotice) {
        Task {
            do {
                try await show(file: notice.file, from: notice.device)
            } catch {
                settings.location = .thisMac
                select(.settings)
                lastError = Self.describe(error)
            }
        }
    }

    func show(file: String, from device: String) async throws {
        filePreview = URL(filePath: try await core.openReceivedFile(device: device, id: file))
    }

    /// The user's other devices, which all can get a file.
    var fileTargets: [PairedDevice] { deviceId == nil ? [] : devices }

    /// Sends a file the user picks to `device`. What came of it, in words;
    /// `nil` when they closed the panel.
    func sendFile(to device: PairedDevice) async -> String? {
        let panel = NSOpenPanel()
        panel.message = "Choose a file to send to \(device.name)."
        panel.prompt = "Send"
        guard await panel.begin() == .OK, let url = panel.url else { return nil }
        return await send(url, to: device)
    }

    func send(_ url: URL, to device: PairedDevice) async -> String {
        do {
            return try await core.sendFile(device: device.id, path: url.path(percentEncoded: false)).line
        } catch {
            return Self.describe(error)
        }
    }
}

/// A file on a device's page, and which device holds it.
struct PlacedFile: Identifiable {
    let row: FileRow
    /// On this Mac: it can be opened here.
    let here: Bool

    var id: String { "\(here) \(row.device) \(row.id)" }

    /// What a page shows: the device's own files, and on another device's
    /// page what waits here for it, first.
    static func on(_ place: Place, mine: [FileRow], theirs: [FileRow]) -> [PlacedFile] {
        guard let device = place.deviceId else { return mine.map { PlacedFile(row: $0, here: true) } }
        let waiting = mine.filter { $0.device == device && $0.goesOut }
        return waiting.map { PlacedFile(row: $0, here: true) } + theirs.map { PlacedFile(row: $0, here: false) }
    }
}

extension FileRow {
    /// Not there yet, as opposed to one that arrived here.
    var goesOut: Bool { state == .waiting || state == .stuck }
}

/// The group Files on a device's page (devices-and-sign-in.md, "Files between
/// devices"). The words are the core's.
struct DeviceFilesGroup: View {
    let session: AppSession
    let place: Place
    /// Receive files, if the page has the device's settings.
    var receive: SettingRow?
    var highlighted = false
    /// Its settings and files can't be changed: it is out of reach.
    var disabled = false
    let change: (String, String?) -> Void

    @State private var all = false
    @State private var deleting: PlacedFile?
    @State private var busy = false
    /// What came of sending, and to which device: the page can change under it.
    @State private var said: (to: String, line: String)?

    private static let shown = 5
    private var device: PairedDevice? { session.devices.first { $0.id == place.deviceId } }
    private var files: [PlacedFile] {
        PlacedFile.on(place, mine: session.files.rows, theirs: device?.files.rows ?? [])
    }

    var body: some View {
        let files = files
        if receive != nil || device != nil || !files.isEmpty {
            SettingsGroup(title: "Files") {
                if let receive {
                    SettingControlRow(row: receive, highlighted: highlighted, change: change)
                        .disabled(disabled)
                }
                if let device {
                    SettingsRow(label: said.flatMap { $0.to == device.id ? $0.line : nil } ?? "Send a file to \(device.name)") {
                        Button("Send File…") { send(to: device) }
                            .disabled(busy)
                    }
                }
                ForEach(all ? files : Array(files.prefix(Self.shown))) { file in
                    FileRowView(
                        file: file, open: { act { try await session.show(file: file.row.id, from: file.row.device) } },
                        retry: { act { try await retry(file) } }, delete: { deleting = file },
                        reveal: { act { try await reveal(file) } })
                        .disabled(busy || (!file.here && disabled))
                }
                if files.count > Self.shown, !all {
                    SettingsRow(label: "\(files.count - Self.shown) more") {
                        Button("Show All") { all = true }
                    }
                }
            }
            .confirmationDialog(
                "Delete “\(deleting?.row.name ?? "")”?",
                isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), presenting: deleting
            ) { file in
                Button("Delete", role: .destructive) { act { try await delete(file) } }
            } message: { file in
                Text(file.row.goesOut ? "It isn't sent then." : "It is deleted for good.")
            }
        }
    }

    private func act(_ work: @escaping @MainActor () async throws -> Void) {
        busy = true
        Task {
            defer { busy = false }
            do { try await work() } catch { session.lastError = AppSession.describe(error) }
        }
    }

    private func send(to device: PairedDevice) {
        busy = true
        Task {
            defer { busy = false }
            if let line = await session.sendFile(to: device) { said = (device.id, line) }
        }
    }

    private func retry(_ file: PlacedFile) async throws {
        if file.here {
            try await session.core.retryFile(id: file.row.id)
        } else {
            try await device?.remote.retryFile(id: file.row.id)
        }
    }

    private func delete(_ file: PlacedFile) async throws {
        if file.here {
            try await session.core.deleteFile(device: file.row.device, id: file.row.id)
        } else {
            try await device?.remote.deleteFile(device: file.row.device, id: file.row.id)
        }
    }

    private func reveal(_ file: PlacedFile) async throws {
        let path = try await session.core.openReceivedFile(device: file.row.device, id: file.row.id)
        NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: path)])
    }
}

struct FileRowView: View {
    let file: PlacedFile
    let open: () -> Void
    let retry: () -> Void
    let delete: () -> Void
    let reveal: () -> Void

    private var row: FileRow { file.row }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.md) {
            Image(systemName: "doc")
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Text(verbatim: row.name)
                        .font(.system(size: AitvarasTokens.Text.body))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if row.state == .new {
                        Circle()
                            .fill(AitvarasTokens.Color.State.running)
                            .frame(width: AitvarasTokens.Space.sm, height: AitvarasTokens.Space.sm)
                            .accessibilityLabel("Not opened yet")
                    }
                }
                Text(verbatim: "\(row.line) · \(Self.time(row.atMs))")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(
                        row.state == .stuck ? AitvarasTokens.Color.State.needsYou : AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if let note = row.note {
                    Text(verbatim: "“\(note)”")
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: AitvarasTokens.Space.md)
            if row.state == .stuck {
                Button("Try Again", action: retry)
            } else if file.here, !row.goesOut {
                Button("Open", action: open)
            }
            Menu {
                if file.here, !row.goesOut { Button("Show in Finder", action: reveal) }
                Button("Delete…", role: .destructive, action: delete)
            } label: {
                Image(systemName: "ellipsis")
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .accessibilityLabel("More for \(row.name)")
        }
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.vertical, AitvarasTokens.Space.sm)
        .frame(minHeight: AitvarasTokens.Space.s4xl)
    }

    private static func time(_ ms: UInt64) -> String {
        let date = Date(timeIntervalSince1970: Double(ms) / 1000)
        return Calendar.current.isDateInToday(date)
            ? date.formatted(date: .omitted, time: .shortened)
            : date.formatted(date: .abbreviated, time: .shortened)
    }
}

/// Send to Device… in the menu of a file.
struct SendToDeviceMenu: View {
    let session: AppSession
    let send: (PairedDevice) -> Void

    var body: some View {
        Menu("Send to Device") {
            ForEach(session.fileTargets, id: \.id) { device in
                Button(device.isOnline ? device.name : "\(device.name) (Away, gets it later)") { send(device) }
            }
        }
        .disabled(session.fileTargets.isEmpty)
    }
}
