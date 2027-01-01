import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Settings, in the main window (⌘,), settings-and-empty-states.md: one
/// scrolling page. The list of pages takes the sidebar's place meanwhile
/// (`SettingsSidebar`). Every setting comes from the core's registry (#232).
struct SettingsPane: View {
    @Bindable var session: AppSession

    private var model: SettingsModel { session.settings }

    var body: some View {
        VStack(spacing: 0) {
            PaneHeader("Settings")
            ScrollView {
                page
                    .frame(maxWidth: AitvarasTokens.Layout.settingsWidth, alignment: .leading)
                    .padding(AitvarasTokens.Space.xl)
                    .frame(maxWidth: .infinity)
            }
        }
        .background(AitvarasTokens.Color.Surface.content)
        .onAppear(perform: followSelection)
        .onChange(of: session.selection) { _, _ in followSelection() }
    }

    /// The sidebar's Devices entry opens a device's page here.
    private func followSelection() {
        guard session.selection == .devices else { return }
        switch model.location {
        case .device, .waitingDevice, .accessAsk, .addDevice: break
        default:
            // What waits for the user comes first.
            model.location = session.devicesToLetIn.first.map { .waitingDevice($0.id) }
                ?? session.accessAsks.first?.location
                ?? session.devices.first.map { .device($0.id) } ?? .addDevice
        }
    }

    @ViewBuilder private var page: some View {
        switch model.location {
        case .chats:
            SettingsPageView(title: "Chats", model: model, rows: model.rows(on: .chats))
        case .dictation:
            WordsPage(model: model)
        case .mcpServers:
            McpServersPage(model: model, projects: session.projects.rows)
        case .permissions:
            PermissionsPage(model: model, projects: session.projects.rows)
        case .thisMac:
            ThisMacPage(session: session)
        case .appearance:
            AppearancePage(model: model)
        case .device(let id):
            if let device = session.devices.first(where: { $0.id == id }) {
                DevicePage(session: session, device: device)
            } else {
                EmptyPage(title: "Device", text: "This device is no longer paired.")
            }
        case .accessAsk(let on, let by):
            if let request = session.accessAsks.first(where: { $0.place.deviceId == on && $0.row.device == by }) {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
                    PageTitle(request.row.name)
                    AccessRequestCard(session: session, request: request).id("\(request.id) \(request.askedMs)")
                }
            } else if let device = session.devices.first(where: { $0.id == on }) {
                // Answered: its page says who may use it now.
                DevicePage(session: session, device: device)
            } else {
                ThisMacPage(session: session)
            }
        case .waitingDevice(let id):
            if let device = session.group.waiting.first(where: { $0.id == id }) {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
                    PageTitle(device.name.isEmpty ? "New device" : device.name)
                    JoinCard(session: session, device: device).id(device.id)
                }
            } else if let device = session.devices.first(where: { $0.id == id }) {
                // It's in now.
                DevicePage(session: session, device: device)
            } else {
                EmptyPage(title: "Device", text: "This device no longer waits.")
            }
        case .addDevice:
            AddDevicePage(session: session)
        }
    }
}

/// The app's sidebar while Settings is open: Back, search, then All devices
/// and Devices. While searching, the results take the pages' place; a
/// result jumps to its setting.
struct SettingsSidebar: View {
    @Bindable var session: AppSession
    let appearance: Appearance
    /// In the open floating bar, whose icons stand in for the header.
    var listOnly = false
    @State private var query = ""

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            if !listOnly { SidebarHeader { SidebarButton(appearance: appearance) } }
            Button {
                query = ""
                session.leaveSettings()
            } label: {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Image(systemName: "chevron.left").frame(width: AitvarasTokens.Icon.frameMd)
                    Text("Back").fontWeight(AitvarasTokens.FontWeight.medium)
                }
            }
            .buttonStyle(SidebarRowStyle())
            .padding(.horizontal, AitvarasTokens.Space.sm)
            // The header has its own height; no gap below it, as for New chat.
            .padding(.top, listOnly ? AitvarasTokens.Space.sm : -AitvarasTokens.Space.sm)
            TextField("Search settings", text: $query)
                .textFieldStyle(.roundedBorder)
                .padding(.horizontal, AitvarasTokens.Space.md)
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    if query.trimmingCharacters(in: .whitespaces).isEmpty {
                        pages
                    } else {
                        results
                    }
                }
                .padding(.horizontal, AitvarasTokens.Space.sm)
                .padding(.bottom, AitvarasTokens.Space.sm)
            }
            .scrollIndicators(.never)
        }
        // The bar stays open while something is searched in it.
        .onChange(of: query.isEmpty) { _, empty in
            if listOnly { appearance.holdFloating(!empty) }
        }
        .onDisappear { if listOnly { appearance.holdFloating(false) } }
    }

    @ViewBuilder private var pages: some View {
        GroupTitle("All devices")
        entry(.chats, "Chats", "bubble.left.and.bubble.right")
        entry(.dictation, "Dictation", "mic")
        entry(.mcpServers, "MCP servers", "sparkles")
        entry(.permissions, "Permissions", "checkmark.shield")
        GroupTitle("Devices")
        entry(.thisMac, "This Mac", "laptopcomputer")
        entry(.appearance, "Appearance", "sun.max", indent: true)
        ForEach(session.devices) { device in
            entry(
                .device(device.id), device.name, device.symbol, dimmed: !device.isOnline,
                hint: device.running ?? device.row.status,
                dot: !device.isOnline ? .stopped : device.running == nil ? .finished : .running)
        }
        ForEach(session.group.waiting, id: \.id) { device in
            entry(
                .waitingDevice(device.id), device.name.isEmpty ? "New device" : device.name,
                device.canApprove ? "questionmark.circle" : "hourglass", dimmed: !device.canApprove)
        }
        ForEach(session.accessAsks) { entry($0.location, $0.row.name, "questionmark.circle") }
        entry(.addDevice, "Add device", "plus")
    }

    @ViewBuilder private var results: some View {
        let hits = session.settings.search(query).filter { $0.page != .project || session.project(for: $0) != nil }
        if hits.isEmpty {
            Text("No settings match.")
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .padding(AitvarasTokens.Space.sm)
        }
        ForEach(Array(hits.enumerated()), id: \.offset) { _, hit in
            Button {
                if hit.page == .project, let project = session.project(for: hit) {
                    session.select(.project(project.id))
                } else if hit.page == .memory {
                    session.select(.memory)
                } else if session.settings.open(hit) == nil {
                    session.lastError = "\(hit.title) is on \(hit.place). Open it there."
                }
                query = ""
                appearance.endPeek()
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(hit.title)
                        .font(.system(size: AitvarasTokens.Text.body))
                        .foregroundStyle(AitvarasTokens.Color.Text.primary)
                    Text(session.place(of: hit))
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, AitvarasTokens.Space.sm)
                .padding(.vertical, 4)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
        }
    }

    private func entry(
        _ location: SettingsLocation, _ title: String, _ symbol: String,
        indent: Bool = false, dimmed: Bool = false, hint: String? = nil, dot: DotState = .seen
    ) -> some View {
        let selected = session.settings.location == location
        return Button {
            session.settings.location = location
            appearance.endPeek()
        } label: {
            // Icons share one column, so every title starts at the same x.
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: symbol).frame(width: AitvarasTokens.Icon.frameMd)
                    // The hint says it in words.
                    .overlay(alignment: .bottomTrailing) { StateDot(state: dot).accessibilityHidden(true) }
                VStack(alignment: .leading, spacing: 0) {
                    Text(title)
                    if let hint {
                        Text(hint)
                            .font(.system(size: AitvarasTokens.Text.caption))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    }
                }
            }
            .font(.system(size: AitvarasTokens.Text.body))
            .foregroundStyle(dimmed ? AitvarasTokens.Color.Text.secondary : AitvarasTokens.Color.Text.primary)
        }
        .buttonStyle(SidebarRowStyle(
            selected: selected, leading: indent ? AitvarasTokens.Space.xl : AitvarasTokens.Space.sm, tall: hint != nil))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct GroupTitle: View {
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.system(size: AitvarasTokens.Text.footnote, weight: .semibold))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .padding(.top, AitvarasTokens.Space.md)
            .padding(.leading, AitvarasTokens.Space.sm)
    }
}

struct PageTitle: View {
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.system(size: AitvarasTokens.Text.title2, weight: .semibold))
            .foregroundStyle(AitvarasTokens.Color.Text.primary)
    }
}

struct EmptyPage: View {
    let title: String
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            PageTitle(title)
            Text(text)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
    }
}

/// A group: its title in secondary footnote text, then a glass card with
/// rows divided by separators.
struct SettingsGroup<Content: View>: View {
    let title: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text(title)
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .padding(.leading, AitvarasTokens.Space.sm)
            VStack(spacing: 0) {
                Group(subviews: content) { rows in
                    ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                        if index > 0 {
                            AitvarasTokens.Color.Line.separator.frame(height: 1)
                                .padding(.leading, AitvarasTokens.Space.lg)
                        }
                        row
                    }
                }
            }
            .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg))
            .overlay {
                RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg)
                    .strokeBorder(AitvarasTokens.Color.Line.separator, lineWidth: 1)
            }
        }
    }
}

/// A row: the label in primary text, an optional hint below it, the
/// control on the right; at least 44 pt high.
struct SettingsRow<Control: View>: View {
    let label: String
    var hint = ""
    var highlighted = false
    /// A phrase in `label` drawn in bold, such as a button name to choose.
    var bold: String?
    /// A command, which has to read exactly as it is.
    var mono = false
    @ViewBuilder let control: Control

    private var labelText: Text {
        var styled = AttributedString(label)
        if let bold, let range = styled.range(of: bold) {
            styled[range].inlinePresentationIntent = .stronglyEmphasized
        }
        return Text(styled)
    }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.md) {
            VStack(alignment: .leading, spacing: 2) {
                labelText
                    .font(.system(size: AitvarasTokens.Text.body, design: mono ? .monospaced : .default))
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                if !hint.isEmpty {
                    Text(hint)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: AitvarasTokens.Space.md)
            control
        }
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.vertical, AitvarasTokens.Space.sm)
        .frame(minHeight: 44)
        .background(highlighted ? AitvarasTokens.Color.Surface.selection : .clear)
    }
}

/// A page of registry settings, grouped by their group titles in order.
struct SettingsPageView: View {
    let title: String
    let model: SettingsModel
    let rows: [SettingRow]
    /// Greyed out with this reason (another device offline).
    var disabledReason: String?
    /// Where a change goes; this Mac's core when `nil`.
    var change: ((String, String?) -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle(title)
            if let disabledReason {
                Label(disabledReason, systemImage: "wifi.slash")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            RegistryGroups(model: model, rows: rows, disabled: disabledReason != nil, change: change)
        }
    }
}

struct RegistryGroups: View {
    let model: SettingsModel
    let rows: [SettingRow]
    var disabled = false
    var change: ((String, String?) -> Void)?
    /// What macOS allows, for the group with the notification settings.
    var notifications = NotificationAccess.allowed

    func notice(in group: String) -> (label: String, hint: String)? {
        rows.contains { $0.group == group && $0.id == SettingIds.notifications } ? notifications.notice : nil
    }

    var body: some View {
        ForEach(groups, id: \.self) { group in
            SettingsGroup(title: group) {
                if let notice = notice(in: group) {
                    SettingsRow(label: notice.label, hint: notice.hint) {
                        Button("Open System Settings…") { NotificationAccess.openSystemSettings() }
                    }
                }
                ForEach(rows.filter { $0.group == group && $0.control.hasRow }, id: \.id) { row in
                    SettingControlRow(
                        row: row, highlighted: model.highlighted == row.id, explainModels: model.explainModels,
                        change: change ?? { id, json in model.set(id, json) })
                }
            }
            .disabled(disabled)
        }
    }

    private var groups: [String] {
        var seen: [String] = []
        for row in rows where row.control.hasRow && !seen.contains(row.group) {
            seen.append(row.group)
        }
        return seen
    }
}

extension SettingControl {
    /// Shown as a row of its own. An action has its own place, and the
    /// addresses and the port are the Network group (`NetworkGroup`).
    var hasRow: Bool {
        switch self {
        case .action, .addresses, .port, .words: false
        case .toggle, .choice, .text, .colorPair: true
        }
    }
}

/// One registry setting with the control its type asks for.
struct SettingControlRow: View {
    let row: SettingRow
    var highlighted = false
    var explainModels: @MainActor (String) -> [(id: String, name: String)] = { _ in [] }
    let change: (String, String?) -> Void

    var body: some View {
        SettingsRow(label: row.name, hint: row.hint, highlighted: highlighted) {
            switch row.control {
            case .toggle:
                Toggle(row.name, isOn: Binding(
                    get: { SettingJSON.bool(row.valueJson) ?? false },
                    set: { change(row.id, SettingJSON.bool($0)) }))
                    .toggleStyle(.aitvaras)
                    .labelsHidden()
            case .choice(let choices):
                choice(choices)
            case .text where row.id.hasPrefix(SettingIds.explain):
                explainer(String(row.id.dropFirst(SettingIds.explain.count)))
            case .text(let maxLength):
                SettingTextField(row: row, maxLength: Int(maxLength), change: change)
            case .colorPair:
                Text((SettingJSON.strings(row.valueJson) ?? []).map { "#\($0)" }.joined(separator: " → "))
                    .font(.system(size: AitvarasTokens.Text.footnote).monospaced())
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            case .addresses, .port, .words, .action:
                EmptyView()
            }
        }
    }

    private func explainer(_ agent: String) -> some View {
        let value = SettingJSON.string(row.valueJson) ?? ""
        return Picker(row.name, selection: Binding(
            get: { value }, set: { change(row.id, SettingJSON.quoted($0)) })
        ) {
            ForEach(ExplainChoices.options(agent: agent, value: value, models: explainModels(agent)), id: \.id) {
                Text(verbatim: $0.name).tag($0.id)
            }
        }
        .labelsHidden()
        .fixedSize()
    }

    @ViewBuilder private func choice(_ choices: [String]) -> some View {
        let selection = Binding(
            get: { SettingJSON.string(row.valueJson) ?? "" },
            set: { change(row.id, SettingJSON.quoted($0)) })
        if choices.count <= 3 {
            SegmentedControl(
                label: row.name, options: choices.map { ($0, SettingChoices.title($0)) }, selection: selection)
        } else {
            Picker(row.name, selection: selection) {
                ForEach(choices, id: \.self) { Text(SettingChoices.title($0)).tag($0) }
            }
            .labelsHidden()
            .fixedSize()
        }
    }
}

/// A text setting: changes when the field is submitted or left.
struct SettingTextField: View {
    let row: SettingRow
    let maxLength: Int
    /// A command, which has to read exactly as it is.
    var mono = false
    let change: (String, String?) -> Void
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        TextField(placeholder, text: $text)
            .font(mono ? .system(size: AitvarasTokens.Text.footnote).monospaced() : nil)
            .textFieldStyle(.roundedBorder)
            .frame(width: 200)
            .focused($focused)
            .onAppear { text = SettingJSON.string(row.valueJson) ?? "" }
            .onChange(of: row.valueJson) { _, json in
                if !focused { text = SettingJSON.string(json) ?? "" }
            }
            .onChange(of: focused) { _, now in if !now { commit() } }
            .onSubmit(commit)
    }

    private var placeholder: String {
        switch row.id {
        case SettingIds.name: "From System Settings"
        case SettingIds.projectSetup: "None"
        default: "Agent's default"
        }
    }

    private func commit() {
        let value = String(text.trimmingCharacters(in: .whitespacesAndNewlines).prefix(maxLength))
        guard value != SettingJSON.string(row.valueJson) else { return }
        change(row.id, SettingJSON.quoted(value))
    }
}

/// How a choice reads.
enum SettingChoices {
    static func title(_ value: String) -> String {
        switch value {
        case "claude": "Claude Code"
        case "codex": "Codex"
        case "pi": "Local models"
        case "ask": "Ask"
        case "auto": "Auto"
        case "fullAccess": "Full access"
        case "system": "Match system"
        case "light": "Light"
        case "dark": "Dark"
        default: value.prefix(1).uppercased() + value.dropFirst()
        }
    }
}
