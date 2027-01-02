import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The activity log: a search field, the windowed list, and "Jump to
/// latest" while scrolled back.
struct ActivityPane: View {
    let session: AppSession
    @State private var query = ""
    @State private var results: ActivitySearch?
    @FocusState private var searchFocused: Bool
    /// The other device whose log is chosen; `nil` is this Mac.
    @State private var chosen: String?

    private struct SearchRequest: Equatable {
        let query: String
        let device: String?
        let retentionRevision: UInt64
    }

    /// The chosen device, while it is still paired.
    private var device: PairedDevice? { chosen.flatMap(session.device) }
    /// The chosen device's log, once it can be shown.
    private var log: DeviceLog? { session.deviceLog.flatMap { $0.device === device ? $0 : nil } }
    /// The list on screen; `nil` while the chosen device can't show its log.
    private var list: ActivityListController? { device == nil ? session.activity : log?.list }
    /// The chosen device is newer, and nothing of its log can be read here.
    private var unreadNote: String? {
        guard let device, device.row.unread, log?.list.state.hasLoaded != true else { return nil }
        return "Update this Mac to see its log."
    }
    /// What can be searched and shown now.
    private var reachable: String? { device.flatMap { $0.takesUpkeep ? $0.id : nil } }

    var body: some View {
        VStack(spacing: 0) {
            header
            if !session.allApprovals.isEmpty {
                ApprovalCardsView(session: session, title: "Waiting for you")
            }
            if !session.undelivered.isEmpty {
                UndeliveredList(rows: session.undelivered) { session.deleteUndelivered($0) }
            }
            ZStack(alignment: .bottomTrailing) {
                if let list {
                    // A list is one scroll view, so another log is another view.
                    ActivityListView(controller: list).id(ObjectIdentifier(list))
                    if !list.state.isFollowing {
                        JumpToLatest(newer: list.state.newer, up: true) { list.jumpToLatest() }
                            .padding(AitvarasTokens.Space.lg)
                            .transition(.opacity)
                    }
                } else {
                    Color.clear
                }
            }
            .overlay(alignment: .top) {
                if let results, searchFocused || !query.isEmpty {
                    SearchResults(results: results) { hit in
                        list?.reveal(hit.seq)
                        searchFocused = false
                    }
                    .padding(.horizontal, AitvarasTokens.Space.lg)
                }
            }
            .overlay {
                if let device, let note = device.logNote ?? unreadNote {
                    EmptyState(title: "No log from \(device.name)", text: note, look: .gray)
                } else if let list, list.state.hasLoaded, list.state.total == 0 {
                    EmptyState(title: "Nothing yet", text: "What agents do shows up here.", look: .gray)
                }
            }
        }
        .onChange(of: reachable, initial: true) { session.showLog(of: reachable) }
        .onChange(of: session.devices.map(\.id)) { if device == nil { chosen = nil } }
        .onDisappear { session.showLog(of: nil) }
        .animation(Motion.allowsMovement ? AitvarasTokens.Spring.snappy : nil, value: list?.state.isFollowing)
        .task(id: SearchRequest(query: query, device: reachable, retentionRevision: session.activityRetentionRevision)) {
            results = nil
            let text = query.trimmingCharacters(in: .whitespaces)
            guard !text.isEmpty, chosen == nil || reachable != nil else {
                return
            }
            // Wait for a pause in typing; a new keystroke cancels this.
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled else { return }
            let matches = await session.search(text, on: device)
            guard !Task.isCancelled else { return }
            results = matches
        }
    }

    private var header: some View {
        PaneHeader {
            PaneTitle(
                title: "Activity",
                detail: list.map { $0.state.total == 1 ? "1 entry" : "\($0.state.total.formatted()) entries" } ?? "")
            Spacer()
            if !session.devicesWithLog.isEmpty {
                Picker("Log of", selection: $chosen) {
                    Text("This Mac").tag(String?.none)
                    ForEach(session.devicesWithLog, id: \.id) { Text(verbatim: $0.name).tag(String?.some($0.id)) }
                }
                .labelsHidden()
                .pickerStyle(.menu)
                .fixedSize()
                .help("Each device keeps its own log")
            }
            TextField("Search activity", text: $query)
                .textFieldStyle(.roundedBorder)
                .frame(maxWidth: 260)
                .focused($searchFocused)
                .onExitCommand { query = "" }
        }
    }
}

/// Hosts the controller's existing scroll view; SwiftUI never rebuilds it.
struct ActivityListView: NSViewRepresentable {
    let controller: ActivityListController

    func makeNSView(context: Context) -> NSScrollView { controller.scrollView }
    func updateNSView(_ view: NSScrollView, context: Context) {}
}

struct JumpToLatest: View {
    let newer: UInt64
    /// The newest is at the top of the list.
    var up = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: AitvarasTokens.Space.s) {
                Image(systemName: up ? "arrow.up" : "arrow.down")
                Text("Jump to Latest")
                if newer > 0 {
                    Text("(\(newer.formatted()) new)").foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            }
            .font(.aitvaras(.footnote, weight: .medium))
            .padding(.horizontal, AitvarasTokens.Space.md)
            .padding(.vertical, AitvarasTokens.Space.s)
        }
        .buttonStyle(.plain)
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .glassPanel(radius: AitvarasTokens.Radius.full)
        .help(up ? "⌘↑" : "⌘↓")
        .keyboardShortcut(up ? .upArrow : .downArrow, modifiers: [.command])
    }
}

struct SearchResults: View {
    let results: ActivitySearch
    let open: (ActivityHit) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(summary)
                .font(.system(size: AitvarasTokens.Text.caption))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .padding(AitvarasTokens.Space.md)
            if !results.hits.isEmpty {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(results.hits, id: \.seq) { hit in
                            Button { open(hit) } label: {
                                HStack {
                                    Text(hit.summary).lineLimit(1)
                                    Spacer()
                                    Text("#\(hit.seq)")
                                        .monospacedDigit()
                                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                                }
                                .contentShape(.rect)
                                .padding(.horizontal, AitvarasTokens.Space.md)
                                .frame(height: AitvarasTokens.Layout.rowHeight)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .frame(maxHeight: 280)
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .frame(maxWidth: 480)
        .glassPanel(radius: AitvarasTokens.Radius.lg)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.top, AitvarasTokens.Space.sm)
    }

    private var summary: String {
        switch results.total {
        case 0: "No matches"
        case 1: "1 match"
        default:
            results.total > UInt64(results.hits.count)
                ? "\(results.total.formatted()) matches, newest \(results.hits.count) shown"
                : "\(results.total.formatted()) matches"
        }
    }
}
