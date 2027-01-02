import AitvarasCore
import AitvarasTokens
import SwiftUI

/// All devices > MCP servers (mcp-servers.md): each server, where it's on,
/// and Remove. Adding one is still to come here.
struct McpServersPage: View {
    let model: SettingsModel
    var projects: [ProjectRow] = []
    var devices: [PairedDevice] = []
    @State private var opened: String?
    @State private var adding = false

    var body: some View {
        if let server = model.mcpServers.rows.first(where: { $0.id == opened }) {
            ServerPage(server: server, model: model, devices: devices) { opened = $0 }
                .id(server.id)
        } else {
            list
        }
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            HStack {
                PageTitle("MCP servers")
                Spacer()
                Button("Add Server…") { adding = true }
                    .buttonStyle(.aitvaras(.secondary))
            }
            if model.mcpServers.rows.isEmpty {
                Text("No servers yet. Add one, or ask an agent to connect one.")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            } else {
                SettingsGroup(title: "Set up once, for every agent on every device") {
                    ForEach(model.mcpServers.rows, id: \.id) { server in
                        Button { opened = server.id } label: {
                            SettingsRow(label: server.name, hint: "\(server.target)\n\(ServerWords.places(server))") {
                                Image(systemName: "chevron.right")
                                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                                    .accessibilityHidden(true)
                            }
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
        .sheet(isPresented: $adding) { AddServerSheet(model: model, projects: projects) { opened = $0 } }
    }
}

/// All devices > Permissions: what was allowed for good, per project, each
/// with Remove.
struct PermissionsPage: View {
    let session: AppSession
    @State private var adding = false

    private var model: SettingsModel { session.settings }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            HStack {
                PageTitle("Permissions")
                Spacer()
                Button("Allow Command…") { adding = true }
                    .buttonStyle(.aitvaras(.secondary))
            }
            if model.grants.rows.isEmpty {
                Text("Nothing yet. Always Allow on a card adds it here.")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            ForEach(allowedIn, id: \.self) { project in
                SettingsGroup(title: project) {
                    ForEach(model.grants.rows.filter { $0.projectName == project }, id: \.id) { grant in
                        SettingsRow(label: grant.tool, hint: grant.hint ?? "Always allowed", mono: grant.folder != nil) {
                            Button("Remove") { model.removeGrant(grant) }
                                .buttonStyle(.plain)
                                .foregroundStyle(AitvarasTokens.Color.Text.link)
                        }
                    }
                }
            }
            if model.grants.rows.contains(where: { $0.folder != nil }) {
                Text("An allowed command can still do anything the sandbox allows: the agent can change the files it runs.")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .sheet(isPresented: $adding) { AllowCommandSheet(session: session) }
    }

    private var allowedIn: [String] {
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
    @State private var access: [AccessRow] = []
    @State private var network: NetworkView?
    @State private var notifications = NotificationAccess.allowed

    private var rows: [SettingRow] { session.settings.rows(on: .device) }

    /// What the two lists below depend on: they are read, not sent.
    private struct Sources: Equatable {
        let devices: [DeviceRow]
        let network: [String]
        let connected: Bool
        let asks: [AccessRow]
    }

    private var sources: Sources {
        Sources(
            devices: session.devices.map(\.row),
            network: rows.filter { $0.control == .addresses || $0.control == .port }.map(\.valueJson),
            connected: session.deviceId != nil, asks: session.group.asks)
    }

    private func reload() async {
        access = (try? await session.core.deviceAccess()) ?? []
        network = (try? await session.core.network()) ?? nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle("This Mac")
            OwnStateBox(state: session.group.state, stopWaiting: session.stopWaiting)
            RegistryGroups(model: session.settings, rows: rows.filter { $0.id == SettingIds.name })
            UpdateSection(updates: session.updates)
            AgentsGroup(session: session, place: .mac)
            AgentVersionsGroup(session: session, place: .mac)
            ModelServersGroup(session: session, place: .mac)
            WebSearchGroup(session: session, place: .mac)
            DictationGroup(dictation: session.dictation)
            AccessGroup(session: session, place: .mac, rows: access) { Task { await reload() } }
            DeviceFilesGroup(
                session: session, place: .mac, receive: rows.first { $0.id == SettingIds.receiveFiles },
                highlighted: session.settings.highlighted == SettingIds.receiveFiles
            ) { session.settings.set($0, $1) }
            RegistryGroups(
                model: session.settings,
                rows: rows.filter { $0.id != SettingIds.name && $0.id != SettingIds.receiveFiles },
                notifications: notifications)
            if let network {
                NetworkGroup(network: network, rows: rows, highlighted: session.settings.highlighted) { id, json in
                    session.settings.set(id, json)
                }
            }
            ActivityRetention(session: session, place: .mac, name: "this Mac", highlighted: session.settings.highlighted == SettingIds.activityClear)
        }
        // Not on the Web search group: it is empty until this has answered,
        // and SwiftUI doesn't call onAppear on an empty view.
        .onAppear(perform: session.startWebSearch)
        .task { notifications = await session.notifier.access() }
        // The user comes back from System Settings.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            Task { notifications = await session.notifier.access() }
        }
        .task(id: sources) {
            await reload()
            // The mesh takes a moment to bind another address or port.
            try? await Task.sleep(for: .seconds(1))
            if !Task.isCancelled { await reload() }
        }
    }
}

/// Clear entries older than 7, 30, 90 or 365 days, after a confirmation
/// card (settings-and-proposals.md, "Activity retention").
struct ActivityRetention: View {
    let session: AppSession
    let place: Place
    /// The device whose log it is, in a sentence.
    let name: String
    var highlighted = false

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
                hint: "Removes them from the activity log and search of \(name) for good.",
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
                guard let removed = try await session.clearActivity(days: days, on: place, listener: listener)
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
                try await session.answerClearing(card.cardId, on: place, approved: approved)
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
                SettingsRow(
                    label: "Light or dark", hint: "⇧⌘L switches.",
                    highlighted: model.highlighted == SettingIds.appearanceMode
                ) {
                    SegmentedControl(
                        label: "Mode", options: Appearance.Mode.allCases.map { ($0, $0.title) },
                        selection: $appearance.mode)
                }
                SettingsRow(
                    label: "Sidebar color",
                    highlighted: model.highlighted == SettingIds.backdrop
                ) {
                    HStack(spacing: AitvarasTokens.Space.sm) {
                        ForEach(Appearance.Backdrop.allCases, id: \.self, content: swatch)
                    }
                }
                if appearance.backdrop == .custom {
                    SettingsRow(
                        label: "Custom colors",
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
                    label: "Chat text size", hint: "⌘+ and ⌘− in a chat.",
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
            RegistryGroups(
                model: session.settings, rows: device.settings.rows.filter { $0.id == SettingIds.name },
                disabled: !device.isOnline, change: change)
            if device.isOnline, let details = device.details {
                if details.mayUse {
                    AgentsGroup(session: session, place: .device(device.id))
                    AgentVersionsGroup(session: session, place: .device(device.id))
                    ModelServersGroup(session: session, place: .device(device.id))
                    WebSearchGroup(session: session, place: .device(device.id))
                }
                AccessGroup(session: session, place: .device(device.id), rows: details.access)
            }
            DeviceFilesGroup(
                session: session, place: .device(device.id),
                receive: device.settings.rows.first { $0.id == SettingIds.receiveFiles },
                disabled: !device.isOnline, change: change)
            // Appearance belongs to the screen in front of you (G1).
            let rows = device.settings.rows.filter {
                $0.control != .action && $0.page != .appearance && $0.id != SettingIds.name
                    && $0.id != SettingIds.receiveFiles
            }
            if !rows.isEmpty {
                if !device.isOnline {
                    Label(device.row.outOfReach, systemImage: "wifi.slash")
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                RegistryGroups(model: session.settings, rows: rows, disabled: !device.isOnline, change: change)
                if let network = device.details?.network {
                    NetworkGroup(network: network, rows: rows, change: change)
                        .disabled(!device.isOnline)
                }
            }
            if device.logCanBeCleared {
                // Another device's page starts without this one's question.
                ActivityRetention(session: session, place: .device(device.id), name: device.name)
                    .id(device.id)
                    .disabled(!device.isOnline)
            }
        }
        .confirmationDialog(
            "Unpair \(device.name)?", isPresented: $unpairing
        ) {
            Button("Unpair", role: .destructive) { session.unpair(device) }
        } message: {
            Text("It can't reach this Mac or your chats until you pair it again.")
        }
    }

    private func change(_ id: String, _ json: String?) {
        Task {
            do {
                try await device.setSetting(id, json)
            } catch {
                session.lastError = AppSession.describe(error)
            }
        }
    }
}

extension GrantRow {
    /// Where an allowed command holds; `nil` for a whole tool.
    var hint: String? { folder.map { "For chats on Pi, in \($0)" } }
}

/// Allow Command: one exact command for a project's folder on one device, so
/// that chats on Pi there stop asking for it.
struct AllowCommandSheet: View {
    let session: AppSession
    @Environment(\.dismiss) private var dismiss
    @State private var project = ""
    @State private var chosen: Place?
    @State private var command = ""
    @State private var adding = false
    @State private var error: String?

    private var projects: [ProjectRow] { session.projects.rows }
    private var places: [Place] { session.placesForCommands(in: project) }
    /// It stays the one that was shown: out of reach, no other takes its
    /// place by itself.
    private var place: Place? {
        guard let chosen else { return places.first }
        return places.contains(chosen) ? chosen : nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text("Allow a command").font(.aitvaras(.title3, weight: .semibold))
                Text("Chats on Pi run exactly this command in the project's folder without asking. \(RequestContent.listNote)")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Picker("Project", selection: $project) {
                ForEach(projects, id: \.id) { Text(verbatim: $0.name).tag($0.id) }
            }
            if places.count > 1 || (place == nil && !places.isEmpty) {
                Picker("Device", selection: Binding(get: { place }, set: { chosen = $0 })) {
                    if place == nil { Text("Choose a device").tag(Place?.none) }
                    ForEach(places, id: \.self) { Text(verbatim: session.name(of: $0)).tag(Place?.some($0)) }
                }
            } else {
                Text(verbatim: place.map { "For its folder on \($0 == .mac ? "this Mac" : session.name(of: $0))." }
                    ?? "No device that can be reached has a folder for this project.")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            TextField("npm test", text: $command)
                .font(.system(size: AitvarasTokens.Text.body, design: .monospaced))
                .accessibilityLabel("Command")
                .onSubmit(add)
            if let error {
                Text(verbatim: error)
                    .foregroundStyle(AitvarasTokens.Color.Accent.destructive)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Allow", action: add)
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canAdd)
            }
        }
        .textFieldStyle(.roundedBorder)
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.sheetWidth)
        .onAppear { project = projects.first(where: { !$0.isGeneral })?.id ?? projects.first?.id ?? "" }
        .onChange(of: project) { if place == nil { chosen = nil } }
        .onChange(of: place, initial: true) { _, place in if let place { chosen = place } }
    }

    private var canAdd: Bool {
        !adding && place != nil && !command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func add() {
        guard canAdd, let place else { return }
        adding = true
        error = nil
        Task {
            defer { adding = false }
            do {
                try await session.allowCommand(command, in: project, on: place)
                dismiss()
            } catch {
                self.error = AppSession.describe(error)
            }
        }
    }
}
