import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The Model servers group of a device's page (#511; devices-and-sign-in.md,
/// "Model servers"): the same for this Mac and every other device.
struct ModelServersGroup: View {
    let session: AppSession
    let place: Place
    @State private var adding = false
    @State private var removing: ModelServerRow?
    @State private var confirming: ModelServerRow?

    var body: some View {
        if session.runsLocalModels(on: place) {
            ModelServerRows(
                servers: session.modelServers(on: place), add: { adding = true }, remove: { removing = $0 },
                confirm: { confirming = $0 }, unconfirm: { session.unconfirmModelServer($0, on: place) })
                .task(id: place) { await session.watchModelServers(on: place) }
                .sheet(isPresented: $adding) { AddModelServerSheet(session: session, place: place) }
                .confirmationDialog(
                    "Remove \(removing?.name ?? "")?",
                    isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                    presenting: removing
                ) { server in
                    Button("Remove", role: .destructive) { session.removeModelServer(server, on: place) }
                } message: { _ in
                    Text("Chats on its models stay, and need another model to go on.")
                }
                .confirmationDialog(
                    "Does “\(confirming?.name ?? "")” run on your own machine?",
                    isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } }),
                    presenting: confirming
                ) { server in
                    Button("Yes, It's Mine") { session.confirmModelServer(server, on: place) }
                } message: { _ in
                    Text("Its models then count as local, so they can get sensitive memories. Say no if it passes requests on to a service.")
                }
        }
    }
}

/// The group's rows, without what they open.
struct ModelServerRows: View {
    /// `nil` while the device didn't say yet.
    let servers: [ModelServerRow]?
    var add: () -> Void = {}
    var remove: (ModelServerRow) -> Void = { _ in }
    var confirm: (ModelServerRow) -> Void = { _ in }
    var unconfirm: (ModelServerRow) -> Void = { _ in }

    var body: some View {
        SettingsGroup(title: "Model servers") {
            ForEach(servers ?? []) { server in
                SettingsRow(label: server.name, hint: Self.hint(server)) {
                    if server.confirmable != nil {
                        Button("My Own Machine…") { confirm(server) }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    }
                    Menu {
                        if server.trust == .confirmed || server.trust == .confirmedElsewhere {
                            Button("No Longer My Own Machine") { unconfirm(server) }
                        }
                        Button("Remove…", role: .destructive) { remove(server) }
                    } label: {
                        Image(systemName: "ellipsis")
                    }
                    .menuStyle(.borderlessButton)
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .accessibilityLabel("Options for \(server.name)")
                }
            }
            SettingsRow(
                label: servers?.isEmpty == true ? "No model servers yet" : "Another server",
                hint: "Ollama, LM Studio, llama.cpp or another server with an OpenAI-compatible address."
            ) {
                Button("Add Server…", action: add)
                    .buttonStyle(.aitvaras(.secondary, size: .sm))
            }
        }
    }

    /// "Ollama, 4 models, http://127.0.0.1:11434", and what it counts as.
    static func hint(_ server: ModelServerRow) -> String {
        let models = server.models.count
        let stands = server.checking ? ["Checking…"]
            : server.problem.map { [$0.hasSuffix(".") ? String($0.dropLast()) : $0] }
            ?? [server.kind?.title, models == 1 ? "1 model" : "\(models) models"].compactMap { $0 }
        let first = (stands + [server.address]).joined(separator: ", ")
        let counts: String? = switch server.trust {
        case .public: "On the internet, so its models count as cloud."
        case .confirmedElsewhere: "Counts as cloud in this network."
        case .unconfirmed: "Counts as cloud until you say it's yours."
        case .thisDevice, .confirmed, nil: nil
        }
        return counts.map { "\(first). \($0)" } ?? first
    }
}

extension ModelServerKind {
    var title: String {
        switch self {
        case .ollama: "Ollama"
        case .llamaCpp: "llama.cpp"
        case .lmStudio: "LM Studio"
        case .other: "OpenAI-compatible"
        }
    }
}

/// Add Server…: its address and a name for it, if the user wants one.
struct AddModelServerSheet: View {
    let session: AppSession
    let place: Place
    @State private var address = ""
    @State private var name = ""
    @State private var problem: String?
    @State private var adding = false
    @Environment(\.dismiss) private var dismiss

    private var trimmed: String { address.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text("Add a model server").font(.aitvaras(.title3, weight: .semibold))
                Text("For chats on \(place == .mac ? "this Mac" : session.name(of: place)), which has to reach it.")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            TextField("Address, such as http://127.0.0.1:1234", text: $address)
                .textFieldStyle(.roundedBorder)
                .onSubmit(add)
            TextField("Name (optional)", text: $name)
                .textFieldStyle(.roundedBorder)
                .onSubmit(add)
            Text(problem ?? "Ollama, LM Studio, llama.cpp or another server with an OpenAI-compatible address.")
                .font(.aitvaras(.footnote))
                .foregroundStyle(problem == nil ? AitvarasTokens.Color.Text.secondary : AitvarasTokens.Color.Risk.text)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Add", action: add)
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(adding || trimmed.isEmpty)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.sheetWidth)
    }

    private func add() {
        guard !adding, !trimmed.isEmpty else { return }
        adding = true
        Task {
            problem = await session.addModelServer(trimmed, name: name, on: place)
            adding = false
            if problem == nil { dismiss() }
        }
    }
}
