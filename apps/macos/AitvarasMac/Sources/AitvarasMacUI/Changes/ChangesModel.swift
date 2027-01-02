import AitvarasCore
import Foundation
import Observation

/// Git for one device's chats: this Mac's core and a paired device's have the
/// same calls.
protocol ChatGit: AnyObject, Sendable {
    func chatChanges(chatId: String) async throws -> ChangesView
    func chatDiff(chatId: String, path: String) async throws -> String
    func commitChanges(chatId: String, message: String, paths: [String]) async throws -> String
    func discardChanges(chatId: String, paths: [String]) async throws
    func pushChatBranch(chatId: String) async throws -> String
    func pullRequestPreview(chatId: String) async throws -> PullRequestDraft
    func openPullRequest(chatId: String, request: PullRequestDraft) async throws -> String
    func acceptGitState(chatId: String) async throws
    func recreateWorktree(chatId: String) async throws
}

extension AitvarasCore: ChatGit {}
extension RemoteCore: ChatGit {}

/// What the Changes view of one chat shows and does
/// (design/components/changes-and-worktrees.md). Git runs on the chat's
/// device; this keeps the picked file, the draft message and the step.
@MainActor
@Observable
final class ChangesModel {
    /// What the bottom bar shows besides the commit row.
    enum Step: Equatable {
        case idle
        case confirmingDiscard
        case pullRequest(PullRequestDraft)
        /// An action waits for its card in the chat.
        case waitingForCard(String)
        case working
    }

    let chat: String
    private let place: Place
    private let core: any ChatGit

    private(set) var changes: ChangesView?
    private(set) var selected: String?
    private(set) var diff: [DiffRow] = []
    var message = ""
    var step: Step = .idle
    /// What the last action did, or why it failed.
    private(set) var notice: String?
    private(set) var failed = false
    /// The notice is about reading the changes, not about an action.
    private var readingFailed = false
    /// The cards that were already waiting when an action started; its own
    /// is the next one of this chat.
    var before: Set<String> = []
    /// Its card was answered; the action runs.
    var answered = false
    /// The pull request the last action opened.
    private(set) var opened: URL?

    init(chat: String, place: Place, core: any ChatGit) {
        self.chat = chat
        self.place = place
        self.core = core
    }

    /// Whether `selection` is still this chat on its device, or its copy.
    func stays(with selection: SidebarSelection) -> Bool {
        selection == .chat(chat, on: place) || selection == .mirror(chat)
    }

    var files: [ChangedFileRow] { changes?.files ?? [] }
    /// Files the device left out of its answer.
    var moreFiles: Int { Int(changes?.moreFiles ?? 0) }
    /// Why the view has nothing to show: its device is away, or too old.
    var unavailable: String? { changes == nil && failed ? notice : nil }
    var hasConflicts: Bool { files.contains { $0.change == .conflicted } }
    /// The bar below shows only when there's something to do or say: a
    /// clean, pushed chat has none (DS38).
    var hasBar: Bool {
        unavailable == nil && (step != .idle || notice != nil || !files.isEmpty || hasUnpushed || offersPullRequest)
    }
    /// Committed work that isn't on the remote yet.
    var hasUnpushed: Bool {
        guard let changes, changes.branch != nil else { return false }
        return changes.ahead > 0 || changes.upstream == nil
    }

    /// A chat's own branch on GitHub or GitLab can become a pull request.
    var offersPullRequest: Bool {
        guard let changes else { return false }
        return changes.forge != nil && changes.inWorktree && changes.branch != nil
    }

    func refresh() async {
        do {
            let changes = try await core.chatChanges(chatId: chat)
            // A device that was away is back.
            if readingFailed { (notice, failed, readingFailed) = (nil, false, false) }
            self.changes = changes
            if let selected, !changes.files.contains(where: { $0.path == selected }) { self.selected = nil }
            if self.selected == nil, let first = changes.files.first { await select(first.path) } else if let selected {
                await select(selected)
            }
            if changes.files.isEmpty { diff = [] }
        } catch {
            reportReading(error)
        }
    }

    func select(_ path: String) async {
        selected = path
        do {
            let text = try await core.chatDiff(chatId: chat, path: path)
            if selected == path { diff = DiffRow.parse(text) }
        } catch {
            if selected == path { diff = [] }
            reportReading(error)
        }
    }

    func commit() async {
        let message = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !message.isEmpty else { return }
        await act(.working) {
            let commit = try await self.core.commitChanges(chatId: self.chat, message: message, paths: [])
            self.message = ""
            return "Committed \(commit.prefix(7))."
        }
    }

    func discard() async {
        let paths = files.map(\.path)
        // None would mean all, also those that came since.
        guard !paths.isEmpty else { return step = .idle }
        await act(.waitingForCard("Discard waits for your answer…")) {
            try await self.core.discardChanges(chatId: self.chat, paths: paths)
            return "Discarded \(paths.count == 1 ? "1 file" : "\(paths.count) files")."
        }
    }

    func push() async {
        await act(.waitingForCard("Push waits for your answer…")) {
            let pushed = try await self.core.pushChatBranch(chatId: self.chat)
            return pushed.isEmpty ? "Pushed." : "Pushed \(pushed)."
        }
    }

    /// Fills the form from the core's suggestion.
    func preparePullRequest() async {
        do {
            step = .pullRequest(try await core.pullRequestPreview(chatId: chat))
        } catch {
            report(error)
        }
    }

    func openPullRequest(_ draft: PullRequestDraft) async {
        await act(.waitingForCard("The pull request waits for your answer…")) {
            let url = try await self.core.openPullRequest(chatId: self.chat, request: draft)
            // Another device's words: only a web address is opened.
            self.opened = URL(string: url).flatMap { ["https", "http"].contains($0.scheme?.lowercased()) ? $0 : nil }
            return "Opened the pull request."
        }
    }

    func acceptGitState() async {
        await act(.working) {
            try await self.core.acceptGitState(chatId: self.chat)
            return nil
        }
    }

    private func act(_ during: Step, _ work: @escaping () async throws -> String?) async {
        step = during
        notice = nil
        opened = nil
        readingFailed = false
        do {
            let done = try await work()
            // A reading that failed meanwhile has said nothing about it.
            (notice, failed, readingFailed) = (done, false, false)
        } catch {
            report(error)
        }
        step = .idle
        await refresh()
    }

    /// What went wrong with an action stays: it may still be done there.
    private func reportReading(_ error: Error) {
        guard !failed || readingFailed else { return }
        report(error)
        readingFailed = true
    }

    private func report(_ error: Error) {
        notice = AppSession.describe(error)
        failed = true
        readingFailed = false
    }
}
