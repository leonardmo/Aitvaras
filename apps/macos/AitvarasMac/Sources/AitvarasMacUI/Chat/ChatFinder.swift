import AitvarasCore
import AitvarasTokens
import SwiftUI

/// A query stays local to the Mac. The sidebar and the open chat have
/// separate selections, but both search the same committed rows.
@MainActor
@Observable
final class ChatFinder {
    var query = "" { didSet { if query != oldValue { restart() } } }
    var toolOutput = true { didSet { restart() } }
    var thinking = false { didSet { restart() } }
    var names = true { didSet { restart() } }
    var focusRequest = 0
    /// The quick input over the window is open (searching all chats).
    var presented = false
    private(set) var hits: [String: ChatMatches] = [:]
    /// The text around each chat's first match, in a search over all chats.
    private(set) var excerpts: [String: String] = [:]
    private(set) var error: String?
    private(set) var selected: UInt64?
    private(set) var searching = false
    private var chatID: String?
    @ObservationIgnored private weak var transcript: TranscriptListController?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var pendingStep: Bool?
    @ObservationIgnored private var refreshAgain = false
    private let core: AitvarasCore

    init(core: AitvarasCore) { self.core = core }

    var active: Bool { !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    var rows: [UInt64] { chatID.flatMap { hits[$0]?.rows } ?? [] }
    var position: String {
        if let selected, let index = rows.firstIndex(of: selected) { return "\(index + 1) of \(rows.count)" }
        return rows.count == 1 ? "1 match" : "\(rows.count) matches"
    }

    func open(_ chat: OpenChat) {
        chatID = chat.id
        transcript = chat.transcript
        focusRequest += 1
    }

    func close() {
        query = ""
        focusRequest = 0
        transcript = nil
        chatID = nil
    }

    func jump(_ seq: UInt64) {
        selected = seq
        search(jump: true)
    }

    func step(back: Bool = false) {
        let matches = rows
        guard !matches.isEmpty else {
            // Return can arrive during the typing delay.
            if searching { pendingStep = back }
            return
        }
        let current = selected.flatMap { matches.firstIndex(of: $0) } ?? (back ? 0 : -1)
        jump(matches[(current + (back ? -1 : 1) + matches.count) % matches.count])
    }

    private func restart() {
        task?.cancel()
        task = nil
        searching = false
        hits = [:]
        excerpts = [:]
        error = nil
        selected = nil
        pendingStep = nil
        transcript?.clearMatch()
        if active { search(debounce: true) }
    }

    /// Coalesce writes during a search. A stream of updates should neither
    /// starve the first result nor cause a second jump.
    func refresh() {
        guard active else { return }
        if task != nil { refreshAgain = true } else { search() }
    }

    private func search(jump: Bool = false, debounce: Bool = false) {
        task?.cancel()
        refreshAgain = false
        searching = true
        let request = ChatSearch(
            query: query, chatId: chatID, toolOutput: toolOutput,
            thinking: thinking, attachmentNames: names, selected: selected)
        task = Task { [weak self, core] in
            do {
                if debounce { try await Task.sleep(for: .milliseconds(100)) }
                let results = try await core.searchChats(request: request)
                guard !Task.isCancelled, let self else { return }
                hits = Dictionary(uniqueKeysWithValues: results.map { ($0.chatId, $0) })
                error = nil
                if let selected {
                    if !rows.contains(selected) {
                        self.selected = nil
                        transcript?.clearMatch()
                    } else if jump {
                        transcript?.showMatch(selected, preview: results.first?.preview ?? "")
                    } else {
                        transcript?.refreshMatch(selected, preview: results.first?.preview ?? "")
                    }
                }
                if request.chatId == nil { try await readExcerpts(of: results, request) }
                guard !Task.isCancelled else { return }
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.error = AppSession.describe(error)
                hits = [:]
                selected = nil
                transcript?.clearMatch()
            }
            guard let self else { return }
            task = nil
            searching = false
            if let back = pendingStep {
                pendingStep = nil
                step(back: back)
            } else if refreshAgain {
                refresh()
            }
        }
    }
}

extension ChatFinder {
    /// How many of the chats found show what was found in them.
    private static let mostExcerpts = 40
    /// How much of an excerpt may come before the match.
    private static let before = 16

    /// A search over all chats says only where. The text around each first
    /// match comes one by one.
    private func readExcerpts(of results: [ChatMatches], _ request: ChatSearch) async throws {
        for match in results.prefix(Self.mostExcerpts) {
            guard let first = match.rows.first else { continue }
            var one = request
            (one.chatId, one.selected) = (match.chatId, first)
            let text = try await core.searchChats(request: one).first?.preview ?? ""
            guard !Task.isCancelled else { return }
            excerpts[match.chatId] = Self.around(text, request.query)
        }
    }

    func isTitleMatch(_ title: String) -> Bool {
        active && title.localizedStandardContains(query.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    /// `text` on one line, starting shortly before the first place that
    /// matches `query`, so that it is in view.
    static func around(_ text: String, _ query: String) -> String {
        let line = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let match = line.localizedStandardRange(of: query),
              let start = line.index(match.lowerBound, offsetBy: -before, limitedBy: line.startIndex),
              start > line.startIndex else { return line }
        let word = line[start..<match.lowerBound].firstIndex(of: " ").map { line.index(after: $0) } ?? match.lowerBound
        return "…" + line[word...]
    }

    /// `text` with every place that matches `query` marked.
    static func marked(_ text: String, _ query: String) -> AttributedString {
        var out = AttributedString(text)
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        var rest = text[...]
        while !query.isEmpty, let match = rest.localizedStandardRange(of: query), !match.isEmpty {
            if let range = Range(match, in: out) { out[range].backgroundColor = AitvarasTokens.Color.State.needsYouRow }
            rest = rest[match.upperBound...]
        }
        return out
    }
}

struct ChatSearchField: View {
    @Bindable var finder: ChatFinder
    let sidebar: Bool
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.xs) {
            Image(systemName: "magnifyingglass").foregroundStyle(AitvarasTokens.Color.Text.secondary)
            TextField(sidebar ? "Search all chats" : "Find in chat", text: $finder.query)
                .textFieldStyle(.plain)
                .focused($focused)
                .onSubmit { if !sidebar { finder.step() } }
                .onExitCommand { finder.close() }
                .onChange(of: finder.focusRequest, initial: true) {
                    if finder.focusRequest > 0 { focused = true }
                }
            if sidebar && finder.active {
                Button { finder.query = "" } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear search")
            }
            Menu {
                Toggle("Tool output", isOn: $finder.toolOutput)
                Toggle("Thinking", isOn: $finder.thinking)
                Toggle("Attachment names", isOn: $finder.names)
            } label: {
                Image(systemName: "line.3.horizontal.decrease.circle")
                    .frame(width: 20, height: 20)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            .accessibilityLabel("Search options")
            .help("Search options")
        }
        .padding(.horizontal, AitvarasTokens.Space.sm)
        .padding(.vertical, AitvarasTokens.Space.s)
        .background(AitvarasTokens.Color.Fill.hover, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
    }
}

struct ChatFindBar: View {
    let finder: ChatFinder

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.s) {
            ChatSearchField(finder: finder, sidebar: false)
            if let error = finder.error {
                Text(error).lineLimit(1).help(error)
            } else if finder.active {
                Text(finder.searching && finder.rows.isEmpty ? "Searching…" : finder.position)
                    .monospacedDigit()
            }
            Button { finder.step(back: true) } label: { Image(systemName: "chevron.up") }
                .accessibilityLabel("Previous match")
                .disabled(finder.rows.isEmpty)
            Button { finder.step() } label: { Image(systemName: "chevron.down") }
                .accessibilityLabel("Next match")
                .disabled(finder.rows.isEmpty)
            Button { finder.close() } label: { Image(systemName: "xmark") }
                .accessibilityLabel("Close Find")
        }
        .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.bottom, AitvarasTokens.Space.s)
    }
}
