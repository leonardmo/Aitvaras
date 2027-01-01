import AitvarasCore
import AitvarasTokens
import SwiftUI

/// One MCP server (mcp-servers.md, "One server"): its address, keys and
/// connection, where it's on, and what each of its tools counts as.
struct ServerPage: View {
    let server: McpServerRow
    let model: SettingsModel
    var devices: [PairedDevice] = []
    /// Goes back to the list, or on to the server an edit made of this one.
    let open: (String?) -> Void
    @State private var editing = false
    @State private var replacing: Secret?
    @State private var addingKey = false
    @State private var removing = false
    @State private var showsAll = false

    private struct Secret: Identifiable {
        let id: String
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            Button { open(nil) } label: { Label("MCP servers", systemImage: "chevron.left") }
                .buttonStyle(.aitvaras(.plain, size: .sm))
            PageTitle(server.name)
            SettingsGroup(title: "Server") {
                SettingsRow(label: server.target, hint: ServerWords.kind(server), mono: server.kind == .stdio) {
                    if server.kind == .http {
                        Button("Edit…") { editing = true }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    }
                }
                ForEach(server.secretSettings, id: \.self) { name in
                    SettingsRow(label: name, hint: "Each device keeps its own, and never shows it") {
                        Button("Replace…") { replacing = Secret(id: name) }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                            .accessibilityLabel("Replace \(name)…")
                    }
                }
                if model.takesFirstKey(server) {
                    SettingsRow(label: "Key", hint: ServerWords.noKey) {
                        Button("Add Key…") { addingKey = true }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    }
                }
                if server.kind == .http { HostedServerRow(server: server, model: model) }
            }
            SettingsGroup(title: "Projects") {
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
            tools
            Button("Remove Server…") { removing = true }
                .buttonStyle(.aitvaras(.destructive))
        }
        .sheet(isPresented: $editing) { EditAddressSheet(server: server, model: model) { open($0) } }
        .sheet(item: $replacing) { giveKey($0.id) }
        .sheet(isPresented: $addingKey) { giveKey(nil) }
        .confirmationDialog("Remove \(server.name)?", isPresented: $removing) {
            Button("Remove", role: .destructive) {
                model.deleteServer(server)
                open(nil)
            }
        } message: {
            Text("Agents can no longer use it on any of your devices.")
        }
    }

    private func giveKey(_ name: String?) -> some View {
        GiveKeySheet(
            server: server, name: name, model: model,
            devices: server.onlyHere ? [] : devices.filter(\.takesChats))
    }

    @ViewBuilder private var tools: some View {
        let rows = model.tools(of: server)
        let shown = showsAll ? rows : Array(rows.prefix(ToolList.shown))
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            if !rows.isEmpty {
                SettingsGroup(title: "Tools") {
                    ForEach(shown, id: \.tool) { tool in
                        SettingsRow(label: tool.tool, hint: tool.changed ? ServerWords.changed : "") {
                            Picker(tool.tool, selection: Binding(
                                get: { tool.mark },
                                set: { model.mark(tool, as: $0, of: server) }
                            )) {
                                Text("Reads").tag(ToolMarkKind.read)
                                Text("Changes").tag(ToolMarkKind.change)
                                Text("Critical").tag(ToolMarkKind.critical)
                            }
                            .labelsHidden()
                            .fixedSize()
                        }
                    }
                }
                if rows.count > ToolList.shown {
                    Button(showsAll ? "Show less" : "Show all \(rows.count) tools") { showsAll.toggle() }
                        .buttonStyle(.aitvaras(.plain, size: .sm))
                }
            }
            Text(rows.isEmpty ? ServerWords.noTools(server) : ServerWords.marks)
                .font(.aitvaras(.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private enum ToolList {
        static let shown = 8
    }
}

enum ServerWords {
    static let marks = "Ask runs reads by itself. Auto also runs changes. Critical tools always ask, except in Full access."
    static let gone = "This device isn't connected any more."
    static let noKey = "None yet. Only for a server that asks for one"
    static let changed = "The server changed it since you set this"

    static func noTools(_ server: McpServerRow) -> String {
        server.kind == .http ? "Its tools show here once this Mac is connected." : "Its tools show here once you marked them on its card."
    }

    static func kind(_ server: McpServerRow) -> String {
        var parts = [server.kind == .http ? "Web address" : "Command"]
        if server.onlyHere { parts.append("only on this device") }
        if server.unencrypted { parts.append("not encrypted") }
        return parts.joined(separator: ", ")
    }

    static func places(_ server: McpServerRow) -> String {
        let on = server.projects.filter(\.on)
        if on.isEmpty { return "Off everywhere" }
        if on.count == server.projects.count { return "On in all projects" }
        return on.count == 1 ? "On in \(on[0].projectName)" : "On in \(on.count) projects"
    }

    static func moves(from old: String, to new: String) -> Bool {
        guard let old = URL(string: old), let new = URL(string: new),
            let from = old.host(), let to = new.host(), !to.isEmpty
        else { return false }
        return from.lowercased() != to.lowercased() || old.scheme != new.scheme || old.port != new.port
    }
}

/// A server's new web address.
struct EditAddressSheet: View {
    let server: McpServerRow
    let model: SettingsModel
    let done: (String) -> Void
    @State private var address = ""

    var body: some View {
        ServerFieldSheet(
            title: "Change the address", note: note, action: "Save", canSave: !address.isEmpty && address != server.target
        ) {
            TextField("https://mcp.example.com/mcp", text: $address)
                .accessibilityLabel("Address")
        } save: {
            done(try await model.changeAddress(of: server, to: address))
        }
        .onAppear { address = server.target }
    }

    private var note: String {
        if ServerWords.moves(from: server.target, to: address.trimmingCharacters(in: .whitespacesAndNewlines)) {
            "This is another host. It doesn't get the key or sign-in of the old one, and what you always allowed asks again."
        } else {
            "On the same host, its key stays. The name can't change: agents call its tools by it."
        }
    }
}

/// A new value for one of a server's secrets, or without a name its first
/// key, on this Mac or on another device, such as a server without a screen.
/// Only that device gets it.
struct GiveKeySheet: View {
    let server: McpServerRow
    let name: String?
    let model: SettingsModel
    var devices: [PairedDevice] = []
    @State private var value = ""
    @State private var place: String?

    private var note: String {
        let what = name == nil ? "The key" : "The new value"
        func others(_ device: String) -> String {
            name == nil
                ? "Your other devices each need it too. \(device) first checks that the server has no sign-in in the browser."
                : "Your other devices keep theirs."
        }
        guard let place else { return "\(what) goes to this Mac's Keychain. \(others("This Mac"))" }
        guard let device = devices.first(where: { $0.id == place }) else { return ServerWords.gone }
        return "\(what) goes to \(device.name). \(others(device.name))"
    }

    var body: some View {
        ServerFieldSheet(
            title: name.map { "Replace \($0)" } ?? "Add a key", note: note,
            action: name == nil ? "Add" : "Replace", canSave: !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        ) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                if !devices.isEmpty || place != nil {
                    Picker("On", selection: $place) {
                        Text("This Mac").tag(String?.none)
                        ForEach(devices, id: \.id) { Text(verbatim: $0.name).tag(Optional($0.id)) }
                        if let place, !devices.contains(where: { $0.id == place }) {
                            Text("Not connected").tag(Optional(place))
                        }
                    }
                }
                SecureField(name == nil ? "Key" : "New value", text: $value)
            }
        } save: {
            try await model.replaceSecret(name, of: server, with: value, on: place, among: devices)
        }
    }
}

/// A sheet with one field that stays open, with the reason, if saving fails.
private struct ServerFieldSheet<Field: View>: View {
    let title: String
    let note: String
    let action: String
    let canSave: Bool
    @ViewBuilder let field: Field
    let save: () async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var saving = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text(verbatim: title).font(.aitvaras(.title3, weight: .semibold))
                Text(verbatim: note)
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            field.onSubmit(run)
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
                Button(action, action: run)
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canSave || saving)
            }
        }
        .textFieldStyle(.roundedBorder)
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.sheetWidth)
    }

    private func run() {
        guard canSave, !saving else { return }
        saving = true
        error = nil
        Task {
            defer { saving = false }
            do {
                try await save()
                dismiss()
            } catch {
                self.error = AppSession.describe(error)
            }
        }
    }
}
