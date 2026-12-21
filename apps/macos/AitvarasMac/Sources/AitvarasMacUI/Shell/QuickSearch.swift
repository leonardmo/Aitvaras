import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The quick input (aitvaras-chat.md, "Overlay shortcut"): a floating glass
/// capsule with the dragon and one line of text. For now it searches every
/// chat; the Aitvaras chat later answers here too.
struct QuickSearch: View {
    @Bindable var finder: ChatFinder
    let model: SidebarModel
    let open: (PlacedChat, UInt64) -> Void

    @FocusState private var focused: Bool
    @State private var selected = 0

    private var hits: [(chat: PlacedChat, seq: UInt64, count: Int)] {
        model.matchGroups { finder.hits[$0.chat.id] != nil }.flatMap(\.chats).compactMap { placed in
            guard let hit = finder.hits[placed.chat.id], let first = hit.rows.first else { return nil }
            return (placed, first, Int(hit.count))
        }
    }

    var body: some View {
        ZStack(alignment: .top) {
            // A press outside closes it.
            Color.clear.contentShape(.rect).onTapGesture { close() }
            VStack(spacing: AitvarasTokens.Space.sm) {
                field
                if finder.active { results }
            }
            .frame(maxWidth: Self.width)
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.top, AitvarasTokens.Space.s4xl * 2)
        }
        // Not in `onAppear`: the field isn't in the window yet then, and the
        // composer's editor would keep the caret. Asked again until it has it.
        .task {
            for _ in 0..<10 where !focused {
                focused = true
                try? await Task.sleep(for: .milliseconds(30))
            }
        }
        .onChange(of: finder.query) { selected = 0 }
    }

    static let width: CGFloat = 560
    static let height: CGFloat = 48

    private var field: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            DragonMark(size: AitvarasTokens.Icon.frameMd, look: .template)
            TextField("Search chats", text: $finder.query)
                .textFieldStyle(.plain)
                .font(.aitvaras(.title3))
                .focused($focused)
                .onSubmit(openSelected)
                .onKeyPress(.downArrow) { move(1) }
                .onKeyPress(.upArrow) { move(-1) }
                .onExitCommand(perform: close)
            Menu {
                Toggle("Tool output", isOn: $finder.toolOutput)
                Toggle("Thinking", isOn: $finder.thinking)
                Toggle("Attachment names", isOn: $finder.names)
            } label: {
                Image(systemName: "line.3.horizontal.decrease")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            .menuStyle(.button)
            .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Search in")
            .accessibilityLabel("Search in")
        }
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .frame(height: Self.height)
        .glassPanel(radius: Self.height / 2)
    }

    @ViewBuilder
    private var results: some View {
        let hits = hits
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
            if let error = finder.error {
                Text(error).foregroundStyle(AitvarasTokens.Color.Text.secondary).padding(AitvarasTokens.Space.sm)
            } else if hits.isEmpty {
                Text(finder.searching ? "Searching…" : "No matches")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .padding(AitvarasTokens.Space.sm)
            } else {
                ScrollView {
                    VStack(spacing: AitvarasTokens.Space.xxs) {
                        ForEach(Array(hits.enumerated()), id: \.element.chat.id) { index, hit in
                            Button { open(hit.chat, hit.seq); close() } label: {
                                HStack(spacing: AitvarasTokens.Space.sm) {
                                    ChatRowLabel(placed: hit.chat, marks: model.marks(hit.chat), now: model.now)
                                    Text(project(of: hit.chat))
                                        .font(.aitvaras(.footnote))
                                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                                    Text("\(hit.count)")
                                        .font(.aitvaras(.footnote))
                                        .monospacedDigit()
                                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                                        .help("Matching messages")
                                }
                            }
                            .buttonStyle(SidebarRowStyle(selected: index == selected))
                            .accessibilityValue("\(hit.count) matching messages")
                        }
                    }
                }
                .frame(maxHeight: 360)
                .scrollIndicators(.never)
            }
        }
        .padding(AitvarasTokens.Space.sm)
        .glassPanel()
    }

    private func project(of placed: PlacedChat) -> String {
        model.projects.first { $0.id == placed.chat.projectId }?.row.name ?? ""
    }

    private func move(_ step: Int) -> KeyPress.Result {
        let count = hits.count
        guard count > 0 else { return .ignored }
        selected = (selected + step + count) % count
        return .handled
    }

    private func openSelected() {
        let hits = hits
        guard hits.indices.contains(selected) else { return }
        open(hits[selected].chat, hits[selected].seq)
        close()
    }

    private func close() {
        finder.presented = false
        finder.query = ""
    }
}
