import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

@MainActor
final class ChangesTests: XCTestCase {
    // MARK: Diff

    func testADiffIsNumberedPerSide() {
        let diff = """
            diff --git a/notes.md b/notes.md
            index 1111111..2222222 100644
            --- a/notes.md
            +++ b/notes.md
            @@ -3,4 +3,5 @@ Title
             keep
            -old line
            +new line
            +another
             tail
            \\ No newline at end of file
            """
        let rows = DiffRow.parse(diff)
        XCTAssertEqual(rows.map(\.kind), [.hunk, .context, .removed, .added, .added, .context])
        XCTAssertEqual(rows[1].old, 3)
        XCTAssertEqual(rows[1].new, 3)
        XCTAssertEqual(rows[2].old, 4)
        XCTAssertNil(rows[2].new)
        XCTAssertEqual(rows[3].new, 4)
        XCTAssertEqual(rows[4].new, 5)
        XCTAssertEqual(rows[5].old, 5)
        XCTAssertEqual(rows[5].new, 6)
        XCTAssertEqual(rows.map(\.sign), ["", "", "−", "+", "+", ""], "the sign carries the meaning, not only color")
    }

    func testACutDiffSaysSo() {
        let rows = DiffRow.parse("@@ -1 +1 @@\n+a\n… (diff cut at 512 KB)\n")
        XCTAssertEqual(rows.map(\.text), ["@@ -1 +1 @@", "a", "… (diff cut at 512 KB)"])
    }

    func testGarbageIsNoRows() {
        XCTAssertEqual(DiffRow.parse(""), [])
        XCTAssertEqual(DiffRow.parse("Binary files a/x.png and b/x.png differ"), [])
        XCTAssertEqual(DiffRow.parse("@@ broken @@\n+x").map(\.new), [nil, 1], "a broken header counts from 1")
    }

    func testEveryChangeHasALetter() {
        let all: [FileChangeKind] = [.added, .modified, .deleted, .renamed, .typeChanged, .untracked, .conflicted]
        XCTAssertEqual(all.map(ChangeLetter.letter), ["A", "M", "D", "R", "T", "N", "!"])
    }

    // MARK: What the view says

    /// A device whose git answers as a test says.
    private final class SaidGit: ChatGit, @unchecked Sendable {
        var away = false
        var push: CoreError?
        var meanwhile: (@Sendable () async -> Void)?
        var url = ""
        var files: [ChangedFileRow] = []
        private(set) var discards: [[String]] = []

        func chatChanges(chatId: String) async throws -> ChangesView {
            if away { throw CoreError.Unreachable(message: "Home server is offline.") }
            return ChangesView(
                folder: "/home/user/site", inWorktree: true, branch: "fix-login", upstream: nil, ahead: 1, behind: 0,
                files: files, disagreement: nil, pushRefusal: nil, forge: .gitHub, moreFiles: 0)
        }
        func chatDiff(chatId: String, path: String) async throws -> String { "" }
        func commitChanges(chatId: String, message: String, paths: [String]) async throws -> String { "" }
        func discardChanges(chatId: String, paths: [String]) async throws { discards.append(paths) }
        func pushChatBranch(chatId: String) async throws -> String {
            await meanwhile?()
            if let push { throw push }
            return "fix-login"
        }
        func pullRequestPreview(chatId: String) async throws -> PullRequestDraft { Self.draft }
        func openPullRequest(chatId: String, request: PullRequestDraft) async throws -> String { url }
        func acceptGitState(chatId: String) async throws {}
        func recreateWorktree(chatId: String) async throws {}

        static let draft = PullRequestDraft(title: "a", description: "", base: "main", head: "fix-login", draft: false)
    }

    /// Away for long: that it may still happen stays, and only what reading
    /// said goes once the device is back.
    func testWhatMayStillBeDoneStays() async {
        let git = SaidGit()
        let model = ChangesModel(chat: "c", place: .device("server"), core: git)
        await model.refresh()
        git.away = true
        git.push = .Unreachable(message: "Home server is offline. It may still be done there.")
        await model.push()
        XCTAssertEqual(model.notice?.contains("may still be done"), true, model.notice ?? "")
        git.away = false
        await model.refresh()
        XCTAssertEqual(model.notice?.contains("may still be done"), true, model.notice ?? "")
        await model.acceptGitState()
        XCTAssertNil(model.notice)
        git.away = true
        await model.refresh()
        XCTAssertEqual(model.notice?.contains("is offline"), true, model.notice ?? "")
        git.away = false
        await model.refresh()
        XCTAssertNil(model.notice)
    }

    /// The view was read while the push ran, and that failed.
    func testAPushThatWorkedSaysSoAfterAFailedReading() async {
        let git = SaidGit()
        let model = ChangesModel(chat: "c", place: .device("server"), core: git)
        git.meanwhile = {
            git.away = true
            await model.refresh()
            git.away = false
        }
        await model.push()
        XCTAssertEqual(model.notice, "Pushed fix-login.")
        XCTAssertFalse(model.failed)
    }

    /// No paths would mean every file, also those that came since.
    func testAnEmptyListDiscardsNothing() async {
        let git = SaidGit()
        let model = ChangesModel(chat: "c", place: .device("server"), core: git)
        await model.refresh()
        await model.discard()
        XCTAssertEqual(git.discards, [])
    }

    func testOnlyAWebAddressIsOpened() async {
        let git = SaidGit()
        let model = ChangesModel(chat: "c", place: .device("server"), core: git)
        for (url, opens) in [("https://example.org/pull/1", true), ("file:///etc/hosts", false), ("aitvaras://pair", false)] {
            git.url = url
            await model.openPullRequest(SaidGit.draft)
            XCTAssertEqual(model.opened != nil, opens, url)
        }
    }

    // MARK: Against the real core and git

    private func git(_ arguments: String..., in folder: URL) throws {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/git")
        process.arguments = ["-C", folder.path] + arguments
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func gitOutput(_ arguments: String..., in folder: String) throws -> String {
        let process = Process()
        let pipe = Pipe()
        process.executableURL = URL(filePath: "/usr/bin/git")
        process.arguments = ["-C", folder] + arguments
        process.standardOutput = pipe
        try process.run()
        process.waitUntilExit()
        return String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    }

    func testAChatInItsOwnWorktreeCommitsThroughTheChangesView() async throws {
        _ = NSApplication.shared
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-changes-\(UUID().uuidString)", isDirectory: true)
        let state = root.appendingPathComponent("state", isDirectory: true)
        let repo = root.appendingPathComponent("repo", isDirectory: true)
        let worktrees = root.appendingPathComponent("worktrees", isDirectory: true)
        for folder in [state, repo, worktrees] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }
        defer { try? FileManager.default.removeItem(at: root) }
        try git("init", "-q", "-b", "main", in: repo)
        try git("config", "user.name", "Test", in: repo)
        try git("config", "user.email", "test@example.org", in: repo)
        try Data("# Repo\n".utf8).write(to: repo.appendingPathComponent("README.md"))
        try git("add", ".", in: repo)
        try git("commit", "-q", "-m", "Start", in: repo)

        let session = try await AppSession.open(
            database: state.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        _ = await session.firstContent(within: .seconds(10))
        let core = session.core
        let project = try await core.createProject(name: "Repo").id
        try await core.setProjectFolder(projectId: project, folder: repo.path)
        try await core.setProjectStorage(projectId: project, storage: .git)
        // Never under the real home folder.
        try await core.setProjectWorktreeRoot(projectId: project, folder: worktrees.path)
        let chat = try await core.startChatWith(
            projectId: project, agent: .claudeCode, text: "Add notes", mode: nil, worktree: true, attachments: [], model: nil, effort: nil)

        let model = ChangesModel(chat: chat, place: .mac, core: core)
        await model.refresh()
        let changes = try XCTUnwrap(model.changes, model.notice ?? "no changes view")
        XCTAssertTrue(changes.inWorktree)
        // /var is /private/var.
        XCTAssertTrue(changes.folder.hasSuffix(worktrees.path.replacingOccurrences(of: "/private", with: "") + "/" + URL(filePath: changes.folder).lastPathComponent), changes.folder)
        XCTAssertNotNil(changes.branch)
        XCTAssertTrue(model.files.isEmpty)

        try Data("hello\n".utf8).write(to: URL(filePath: changes.folder).appendingPathComponent("notes.txt"))
        await model.refresh()
        XCTAssertEqual(model.files.map(\.path), ["notes.txt"])
        XCTAssertEqual(model.selected, "notes.txt", "the first file is picked")
        XCTAssertEqual(model.diff.filter { $0.kind == .added }.map(\.text), ["hello"])

        model.message = "   "
        await model.commit()
        XCTAssertEqual(model.files.count, 1, "no empty message")
        model.message = "Add notes"
        await model.commit()
        XCTAssertFalse(model.failed, model.notice ?? "")
        XCTAssertTrue(model.files.isEmpty)
        XCTAssertEqual(model.message, "")
        XCTAssertTrue(model.hasUnpushed, "the branch has no upstream yet")
        let log = try gitOutput("log", "-1", "--format=%s|%an", in: changes.folder)
        XCTAssertEqual(log.trimmingCharacters(in: .whitespacesAndNewlines), "Add notes|Test", "the user's identity, no attribution")
        XCTAssertNil(model.changes?.forge, "no forge without a remote")

        // Archiving keeps a worktree with unpushed work and says why.
        for _ in 0..<50 where session.summary(of: chat, on: .mac)?.worktree == nil {
            try await Task.sleep(for: .milliseconds(100))
        }
        session.setArchived(true, for: chat, on: .mac)
        for _ in 0..<50 where session.keptWorktrees[chat] == nil {
            try await Task.sleep(for: .milliseconds(100))
        }
        let reason = try XCTUnwrap(session.keptWorktrees[chat])
        XCTAssertTrue(reason.contains("isn't merged or pushed"), reason)
        XCTAssertTrue(FileManager.default.fileExists(atPath: changes.folder))

        session.removeWorktree(of: chat)
        for _ in 0..<50 where FileManager.default.fileExists(atPath: changes.folder) {
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: changes.folder), "removed once asked")
        // The folder goes first; the session hears of it a moment later.
        for _ in 0..<50 where session.keptWorktrees[chat] != nil {
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertNil(session.keptWorktrees[chat])
        let branches = try gitOutput("branch", "--list", changes.branch ?? "-", in: repo.path)
        XCTAssertFalse(branches.isEmpty, "the branch stays")
        await session.close()
    }
}
