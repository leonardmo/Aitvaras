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

    private struct SearchRequest: Equatable {
        let query: String
        let retentionRevision: UInt64
    }

    private var follow: ActivityFollowState { session.activity.state }

    var body: some View {
        VStack(spacing: 0) {
            header
            if !session.allApprovals.isEmpty {
                ApprovalCardsView(session: session, title: "Waiting for you")
            }
            ZStack(alignment: .bottomTrailing) {
                ActivityListView(controller: session.activity)
                if !follow.isFollowing {
                    JumpToLatest(newer: follow.newer, up: true) { session.activity.jumpToLatest() }
                        .padding(AitvarasTokens.Space.lg)
                        .transition(.opacity)
                }
            }
            .overlay(alignment: .top) {
                if let results, searchFocused || !query.isEmpty {
                    SearchResults(results: results) { hit in
                        session.activity.reveal(hit.seq)
                        searchFocused = false
                    }
                    .padding(.horizontal, AitvarasTokens.Space.lg)
                }
            }
            .overlay {
                if follow.total == 0 {
                    EmptyState(title: "Nothing yet", text: "What agents do shows up here.", look: .gray)
                }
            }
        }
        .animation(Motion.allowsMovement ? AitvarasTokens.Spring.snappy : nil, value: follow.isFollowing)
        .task(id: SearchRequest(query: query, retentionRevision: session.activityRetentionRevision)) {
            results = nil
            let text = query.trimmingCharacters(in: .whitespaces)
            guard !text.isEmpty else {
                return
            }
            // Wait for a pause in typing; a new keystroke cancels this.
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled else { return }
            let matches = await session.search(text)
            guard !Task.isCancelled else { return }
            results = matches
        }
    }

    private var header: some View {
        PaneHeader {
            PaneTitle(
                title: "Activity",
                detail: follow.total == 1 ? "1 entry" : "\(follow.total.formatted()) entries")
            Spacer()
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
