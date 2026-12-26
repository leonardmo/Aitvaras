import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The Web search group of a device's page (#515; devices-and-sign-in.md,
/// "Web search"): what its chats on local models search with.
struct WebSearchGroup: View {
    let session: AppSession
    let place: Place
    @State private var settingUp = false
    @State private var removing = false

    var body: some View {
        group.onAppear { if place == .mac { session.startWebSearch() } }
    }

    @ViewBuilder private var group: some View {
        // An older device doesn't say anything about it.
        if session.runsLocalModels(on: place), let view = session.webSearch(on: place) {
            WebSearchRow(view: view, setUp: { settingUp = true }, remove: { removing = true })
                .sheet(isPresented: $settingUp) {
                    SetUpSearchSheet(session: session, place: place, service: view.service)
                }
                .confirmationDialog("Remove \(view.service?.name ?? "")?", isPresented: $removing) {
                    Button("Remove", role: .destructive) { session.removeWebSearch(on: place) }
                } message: {
                    Text(Self.removal(view.service))
                }
        }
    }

    static func removal(_ service: WebSearchService?) -> String {
        "Local models can't search the web then." + (service?.kind == .searxng ? "" : " Your key is deleted from the device.")
    }
}

/// The group's row, without what it opens.
struct WebSearchRow: View {
    let view: WebSearchView
    var setUp: () -> Void = {}
    var remove: () -> Void = {}

    var body: some View {
        SettingsGroup(title: "Web search") {
            SettingsRow(label: view.service?.name ?? "No search service yet", hint: Self.hint(view)) {
                if view.service == nil {
                    Button("Set Up…", action: setUp)
                        .buttonStyle(.aitvaras(.secondary, size: .sm))
                } else {
                    Menu {
                        Button("Change…", action: setUp)
                        Button("Remove…", role: .destructive, action: remove)
                    } label: {
                        Image(systemName: "ellipsis")
                    }
                    .menuStyle(.borderlessButton)
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .accessibilityLabel("Options for web search")
                }
            }
        }
    }

    static func hint(_ view: WebSearchView) -> String {
        guard let service = view.service else {
            return "Local models can't search the web without one. Opening pages works."
        }
        if let problem = service.problem { return problem }
        if !view.webAccess { return "Web access is off, so nothing is searched." }
        return service.address ?? "With your key"
    }
}

/// Set Up…: the service, and its address or key. It is tried before it is
/// kept, on the device it is for.
struct SetUpSearchSheet: View {
    let session: AppSession
    let place: Place
    @State private var kind: SearchServiceKind
    @State private var address: String
    @State private var key = ""
    @State private var problem: String?
    @State private var checking = false
    @Environment(\.dismiss) private var dismiss
    private let choices = searchServiceChoices()

    init(session: AppSession, place: Place, service: WebSearchService?) {
        self.session = session
        self.place = place
        _kind = State(initialValue: service?.kind ?? .searxng)
        _address = State(initialValue: service?.address ?? "")
    }

    private var choice: SearchServiceChoice? { choices.first { $0.kind == kind } }
    private var needsKey: Bool { choice?.needsKey == true }
    private var ready: Bool {
        !(needsKey ? key : address).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text("Set up web search").font(.aitvaras(.title3, weight: .semibold))
                Text("For chats on local models on \(place == .mac ? "this Mac" : session.name(of: place)).")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            Picker("Service", selection: $kind) {
                ForEach(choices, id: \.kind) { Text(verbatim: $0.name).tag($0.kind) }
            }
            .onChange(of: kind) {
                key = ""
                problem = nil
            }
            if needsKey {
                SecureField("Key", text: $key).onSubmit(save)
            } else {
                TextField("Address, such as http://127.0.0.1:8888", text: $address).onSubmit(save)
            }
            if let problem {
                Text(verbatim: problem)
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Risk.text)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text(verbatim: choice?.terms ?? "")
                .font(.aitvaras(.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button(checking ? "Checking…" : "Save", action: save)
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(checking || !ready)
            }
        }
        .textFieldStyle(.roundedBorder)
        .disabled(checking)
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.sheetWidth)
    }

    private func save() {
        guard !checking, ready else { return }
        checking = true
        let input = WebSearchInput(kind: kind, address: needsKey ? "" : address, key: needsKey ? key : "")
        Task {
            problem = await session.setWebSearch(input, on: place)
            checking = false
            if problem == nil { dismiss() }
        }
    }
}
