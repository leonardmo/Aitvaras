import AitvarasCore
import AitvarasTokens
import SwiftUI

/// All devices > MCP servers (mcp-servers.md): each server, where it's on,
/// and Remove. Adding one is still to come here.
struct McpServersPage: View {
    let model: SettingsModel
    @State private var removing: McpServerRow?

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle("MCP servers")
            if model.mcpServers.rows.isEmpty {
                Text("No MCP servers yet. Ask an agent to set one up; it comes back as a card to approve.")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            ForEach(model.mcpServers.rows, id: \.id) { server in
                SettingsGroup(title: server.name) {
                    SettingsRow(label: server.target, hint: kind(server)) {
                        Button("Remove…") { removing = server }
                            .buttonStyle(.plain)
                            .foregroundStyle(AitvarasTokens.Color.Text.link)
                    }
                    ForEach(server.projects, id: \.projectId) { project in
                        SettingsRow(label: project.projectName) {
                            Toggle(project.projectName, isOn: Binding(
                                get: { project.on },
                                set: { model.setServer(server, on: $0, in: project.projectId) }))
                                .toggleStyle(.aitvaras)
                                .labelsHidden()
                        }
                    }
                }
            }
        }
        .confirmationDialog(
            "Remove \(removing?.name ?? "")?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            presenting: removing
        ) { server in
            Button("Remove", role: .destructive) { model.deleteServer(server) }
        } message: { _ in
            Text("Agents can no longer use it on any of your devices.")
        }
    }

    private func kind(_ server: McpServerRow) -> String {
        var parts = [server.kind == .http ? "URL" : "Command"]
        if server.unencrypted { parts.append("not encrypted") }
        if server.runsLocallyOnly { parts.append("this device only") }
        if !server.secretSettings.isEmpty { parts.append("secrets: \(server.secretSettings.joined(separator: ", "))") }
        return parts.joined(separator: " · ")
    }
}

/// All devices > Permissions: what was allowed for good, per project, each
/// with Remove.
struct PermissionsPage: View {
    let model: SettingsModel

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle("Permissions")
            if model.grants.rows.isEmpty {
                Text("Nothing is always allowed. When you choose Always allow in this project on a card, it shows here.")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            ForEach(projects, id: \.self) { project in
                SettingsGroup(title: project) {
                    ForEach(model.grants.rows.filter { $0.projectName == project }, id: \.id) { grant in
                        SettingsRow(label: grant.tool, hint: "Always allowed") {
                            Button("Remove") { model.removeGrant(grant) }
                                .buttonStyle(.plain)
                                .foregroundStyle(AitvarasTokens.Color.Text.link)
                        }
                    }
                }
            }
        }
    }

    private var projects: [String] {
        var seen: [String] = []
        for grant in model.grants.rows where !seen.contains(grant.projectName) {
            seen.append(grant.projectName)
        }
        return seen
    }
}

/// Devices > This Mac: its own settings and its activity log.
struct ThisMacPage: View {
    let session: AppSession

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle("This Mac")
            OwnStateBox(state: session.group.state, stopWaiting: session.stopWaiting)
            UpdateSection(updates: session.updates)
            RegistryGroups(model: session.settings, rows: session.settings.rows(on: .device))
            ActivityRetention(session: session, highlighted: session.settings.highlighted == SettingIds.activityClear)
        }
    }
}

/// Clear entries older than 7, 30, 90 or 365 days, after a confirmation
/// card (settings-and-proposals.md, "Activity retention").
private struct ActivityRetention: View {
    let session: AppSession
    let highlighted: Bool

    @State private var days: UInt32 = 30
    @State private var confirmation: Confirmation?
    @State private var answering = false
    @State private var clearing = false
    @State private var feedback: String?

    private struct Confirmation {
        let cardId: String
        let summary: String
    }

    var body: some View {
        SettingsGroup(title: "Activity") {
            SettingsRow(
                label: "Clear entries older than",
                hint: "Removes them from this Mac's activity log and search for good.",
                highlighted: highlighted
            ) {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Picker("Age", selection: $days) {
                        ForEach([7, 30, 90, 365] as [UInt32], id: \.self) { age in
                            Text("\(age) days").tag(age)
                        }
                    }
                    .labelsHidden()
                    .fixedSize()
                    Button("Clear…", role: .destructive) { requestClear() }
                }
                .disabled(clearing)
            }
            if let card = confirmation {
                SettingsRow(label: card.summary) {
                    HStack {
                        Button("Cancel") { answer(card, approved: false) }
                        Button("Clear Entries", role: .destructive) { answer(card, approved: true) }
                    }
                    .disabled(answering)
                }
            }
            if let feedback {
                SettingsRow(label: feedback) { EmptyView() }
            }
        }
    }

    private func requestClear() {
        clearing = true
        feedback = nil
        let listener = ActivityClearDialog { cardId, summary in
            confirmation = Confirmation(cardId: cardId, summary: summary)
        }
        Task {
            defer {
                clearing = false
                confirmation = nil
            }
            do {
                guard let removed = try await session.clearActivity(days: days, listener: listener)
                else { return }
                switch removed {
                case 0: feedback = "No entries were old enough to clear."
                case 1: feedback = "Cleared 1 entry."
                default: feedback = "Cleared \(removed.formatted()) entries."
                }
            } catch {
                feedback = AppSession.describe(error)
            }
        }
    }

    private func answer(_ card: Confirmation, approved: Bool) {
        answering = true
        feedback = nil
        Task {
            defer { answering = false }
            do {
                if approved {
                    try await session.core.approve(cardId: card.cardId, forProject: false)
                } else {
                    try await session.core.deny(cardId: card.cardId, reason: nil)
                }
                confirmation = nil
            } catch {
                feedback = AppSession.describe(error)
            }
        }
    }
}

private final class ActivityClearDialog: ActivityClearListener {
    let present: @MainActor @Sendable (String, String) -> Void

    init(present: @escaping @MainActor @Sendable (String, String) -> Void) {
        self.present = present
    }

    func confirm(cardId: String, summary: String) {
        Task { @MainActor in present(cardId, summary) }
    }
}

/// Devices > This Mac > Appearance: light or dark, the backdrop, motion.
/// The values are the core's; `Appearance` sends changes there.
struct AppearancePage: View {
    let model: SettingsModel
    @Bindable var appearance: Appearance = .shared

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle("Appearance")
            SettingsGroup(title: "Appearance") {
                SettingsRow(label: "Light or dark", highlighted: model.highlighted == SettingIds.appearanceMode) {
                    SegmentedControl(
                        label: "Mode", options: Appearance.Mode.allCases.map { ($0, $0.title) },
                        selection: $appearance.mode)
                }
                SettingsRow(
                    label: "Backdrop", hint: "Behind the sidebar.",
                    highlighted: model.highlighted == SettingIds.backdrop
                ) {
                    HStack(spacing: AitvarasTokens.Space.sm) {
                        ForEach(Appearance.Backdrop.allCases, id: \.self, content: swatch)
                    }
                }
                if appearance.backdrop == .custom {
                    SettingsRow(
                        label: "Custom colors", hint: "The two colors of the custom backdrop.",
                        highlighted: model.highlighted == SettingIds.backdropColors
                    ) {
                        HStack(spacing: AitvarasTokens.Space.sm) {
                            ColorPicker("From", selection: color(0), supportsOpacity: false)
                            ColorPicker("To", selection: color(1), supportsOpacity: false)
                        }
                        .labelsHidden()
                    }
                }
                SettingsRow(
                    label: "Chat text size", hint: "⌘+ and ⌘− in a chat, ⌘0 for the default.",
                    highlighted: model.highlighted == SettingIds.chatTextSize
                ) {
                    Picker("Chat text size", selection: $appearance.chatSize) {
                        ForEach(Self.chatSizes, id: \.self) { size in
                            Text("\(Int(size)) pt").tag(size)
                        }
                    }
                    .labelsHidden()
                    .fixedSize()
                }
            }
            RegistryGroups(
                model: model,
                rows: model.rows(on: .appearance).filter { $0.group != "Appearance" })
        }
    }

    private static let chatSizes = Array(
        stride(
            from: AitvarasTokens.Chat.sizeMin, through: AitvarasTokens.Chat.sizeMax,
            by: AitvarasTokens.Chat.sizeStep))

    private func swatch(_ backdrop: Appearance.Backdrop) -> some View {
        Button { appearance.backdrop = backdrop } label: {
            Circle()
                .fill(LinearGradient(
                    gradient: appearance.gradient(backdrop), startPoint: .topLeading, endPoint: .bottomTrailing))
                .frame(width: 22, height: 22)
                .padding(2)
                .overlay {
                    if appearance.backdrop == backdrop {
                        Circle().strokeBorder(AitvarasTokens.Color.Line.focus, lineWidth: 2)
                    }
                }
        }
        .buttonStyle(.plain)
        .help(backdrop.rawValue.capitalized)
        .accessibilityLabel("\(backdrop.rawValue.capitalized) backdrop")
        .accessibilityAddTraits(appearance.backdrop == backdrop ? .isSelected : [])
    }

    private func color(_ index: Int) -> Binding<Color> {
        Binding(
            get: { Color(hex: appearance.customColors[index]) ?? .accentColor },
            set: { if let hex = $0.hex { appearance.customColors[index] = hex } })
    }
}

/// Devices > a paired device: its status, agent CLIs and sign-ins, and its
/// own settings, changed through its policy. Offline, they're greyed out
/// with the reason.
struct DevicePage: View {
    let session: AppSession
    let device: PairedDevice
    @State private var unpairing = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle(device.name)
            DeviceSection(session: session, device: device) { unpairing = true }
            // Appearance belongs to the screen in front of you (G1).
            let rows = device.settings.rows.filter { $0.control != .action && $0.page != .appearance }
            if !rows.isEmpty {
                if !device.isOnline {
                    Label(device.row.outOfReach, systemImage: "wifi.slash")
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                RegistryGroups(model: session.settings, rows: rows, disabled: !device.isOnline) { id, json in
                    Task {
                        do {
                            try await device.setSetting(id, json)
                        } catch {
                            session.lastError = AppSession.describe(error)
                        }
                    }
                }
            }
        }
        .confirmationDialog(
            "Unpair \(device.name)?", isPresented: $unpairing
        ) {
            Button("Unpair", role: .destructive) { session.unpair(device) }
        } message: {
            Text("\(device.name) is removed from all your devices. To bring it back, pair it again. Its chats stay on it, and the copies you have stay readable.")
        }
    }
}
