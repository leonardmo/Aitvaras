import AitvarasCore
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// The Memory page (#224) against the real core: what the user adds shows
/// in its section, filters ask the core for other rows, Undo and the trash
/// work, and every state of the page renders. Then a chat's memory lines.
@MainActor
final class MemoryTests: XCTestCase {
    private var directory: URL!
    private var session: AppSession!

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-memory-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        try await until("the page loads") { session.memory.rows.hasLoaded }
    }

    override func tearDown() async throws {
        await session.close()
        session = nil
        try? FileManager.default.removeItem(at: directory)
    }

    private func until(
        _ what: String, timeout: Duration = .seconds(20), _ condition: () -> Bool
    ) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    private var memories: [MemoryRow] {
        session.memory.rows.rows.compactMap { row -> MemoryRow? in
            if case .memory(let memory) = row.item { memory } else { nil }
        }
    }

    private func input(_ title: String, alwaysKnown: Bool = false) -> NewMemoryInput {
        NewMemoryInput(
            title: title, text: "\(title), and why.", scope: .general, alwaysKnown: alwaysKnown, sensitive: false)
    }

    func testAddedMemoriesShowInTheirSections() async throws {
        let model = session.memory
        try await model.add(input("Prefers short answers", alwaysKnown: true))
        try await model.add(input("Tests run with npm test"))
        try await until("both memories") { memories.count == 2 }
        XCTAssertEqual(model.sections.map(\.id), [.recentChanges, .alwaysKnown, .memories])
        XCTAssertEqual(model.sections.map { MemoryModel.title(of: $0.id) }, ["Recent changes", "Always known", "Memories"])
        XCTAssertEqual(memories.map(\.title), ["Prefers short answers", "Tests run with npm test"])
    }

    func testFiltersAskTheCoreForOtherRows() async throws {
        let model = session.memory
        try await model.add(input("The trip starts on May 3"))
        try await until("the memory") { memories.count == 1 }
        model.trash(memories[0])
        try await until("it left the page") { memories.isEmpty }
        model.filter.state = .trash
        try await until("the trash") { memories.count == 1 }
        guard case .trashed = memories[0].state else { return XCTFail("not in the trash") }
        XCTAssertEqual(model.sections.map(\.id), [.trash])
        model.restore(memories[0])
        try await until("restored") { memories.isEmpty }
        model.filter = MemoryModel.defaultFilter
        try await until("back in use") { memories.count == 1 }
        model.filter.search = "zebra"
        try await until("no match") { memories.isEmpty && model.sections.isEmpty }
    }

    func testUndoFromRecentChanges() async throws {
        let model = session.memory
        try await model.add(input("Prefers short answers"))
        try await until("the memory") { memories.count == 1 }
        model.setAlwaysKnown(memories[0], true)
        try await until("always known") { memories.first?.alwaysKnown == true }
        let change = try XCTUnwrap(model.rows.rows.lazy.compactMap { row -> MemoryChangeRow? in
            if case .change(let change) = row.item, change.canUndo { change } else { nil }
        }.first)
        XCTAssertEqual(change.fields, [.alwaysKnown])
        model.undo(change)
        try await until("undone") { memories.first?.alwaysKnown == false }
        // An undo that comes too late says why.
        model.undo(change)
        try await until("the refusal") { session.lastError != nil }
    }

    func testMovingTheMemoryOutOfThePageClosesItsEditSheet() async throws {
        let model = session.memory
        try await model.add(input("Prefers short answers"))
        try await until("the memory") { memories.count == 1 }
        let memory = try XCTUnwrap(memories.first)
        model.editing = memory

        try await session.core.trashMemory(memoryId: memory.id)
        try await until("the sheet candidate was removed") { model.editing == nil }
    }

    func testDeleteNowWaitsForPolicyAndCanBeCancelled() async throws {
        let model = session.memory
        try await model.add(input("Prefers short answers"))
        try await until("the memory") { memories.count == 1 }
        let memory = try XCTUnwrap(memories.first)
        try await session.core.trashMemory(memoryId: memory.id)
        model.filter.state = .trash
        try await until("the memory in Trash") {
            if case .some(.trashed) = memories.first?.state { return true }
            return false
        }

        model.erase(memory)
        try await until("the pending policy card") { model.eraseConfirmation != nil }
        XCTAssertEqual(memories.first?.id, memory.id)
        XCTAssertEqual(model.eraseConfirmation?.text, memory.text, "the dialog says which one goes")
        model.answerErase(try XCTUnwrap(model.eraseConfirmation), approve: false)
        try await until("the cancelled confirmation") { model.eraseConfirmation == nil }
        XCTAssertEqual(memories.first?.id, memory.id)

        model.erase(memory)
        try await until("the new policy card") { model.eraseConfirmation != nil }
        model.answerErase(try XCTUnwrap(model.eraseConfirmation), approve: true)
        try await until("the memory is gone") { memories.isEmpty }
    }

    func testAnEditSendsOnlyWhatChanged() {
        let memory = MemoryRow(
            id: "m", title: "Tomatoes", text: "Sown in April.", projectId: nil, projectName: nil, source: .you,
            createdMs: 0, changedMs: 0, usedMs: nil, endMs: nil, state: .active, alwaysKnown: false,
            sensitive: true)
        let edit = MemorySheet.edit(
            from: memory, title: "Tomatoes", text: "Sown in the first week of April.", projectId: "p",
            alwaysKnown: false, localOnly: true)
        XCTAssertNil(edit.title)
        XCTAssertEqual(edit.text, "Sown in the first week of April.")
        XCTAssertEqual(edit.scope, .project(projectId: "p"))
        XCTAssertNil(edit.alwaysKnown)
        XCTAssertNil(edit.sensitive)
    }

    func testWords() {
        XCTAssertEqual(MemoryWords.source(.you), "You added it")
        XCTAssertEqual(
            MemoryWords.source(.agent(agent: "claude", chatId: "c", chatTitle: "Plan the week")),
            "From “Plan the week”")
        XCTAssertEqual(
            MemoryWords.by(.agent(agent: "codex", chatId: "c", chatTitle: nil)),
            "Codex in a chat on another device")
        let change = MemoryChangeRow(
            id: "c", memoryId: "m", kind: .trashed, title: nil, by: .you, atMs: 0, fields: [.state],
            textBefore: nil, canUndo: false)
        XCTAssertEqual(MemoryWords.change(change), "Moved to trash: Erased")
        let now = Date(timeIntervalSince1970: 1_000_000)
        XCTAssertEqual(
            MemoryWords.erasing(at: UInt64((now.timeIntervalSince1970 + 29 * 86_400) * 1000), now: now),
            "Deleted for good in 29 days")
        XCTAssertEqual(MemoryWords.erasing(at: 0, now: now), "Deleted for good today")
    }

    func testEveryStateOfThePageRenders() async throws {
        let model = session.memory
        try await model.add(input("Prefers short answers", alwaysKnown: true))
        try await until("the memory") { memories.count == 1 }
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1000, height: 700),
            styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: MemoryPane(session: session, model: model))
        window.contentView = host
        for state: MemoryStateFilter in [.inUse, .archived, .trash] {
            model.filter.state = state
            host.layoutSubtreeIfNeeded()
            XCTAssertGreaterThan(host.fittingSize.height, 0, "\(state)")
        }
    }

    func testTheSidebarOpensThePage() {
        session.select(.memory)
        XCTAssertEqual(session.selection, .memory)
    }
}

/// A chat's memory lines (transcript-and-cards.md, "Memory").
@MainActor
final class MemoryLineTests: XCTestCase {
    private func line(
        _ kind: MemoryLineKind, titles: [String?], undo: Bool = false, undone: Bool = false
    ) -> MemoryLineView {
        MemoryLineView(
            kind: kind,
            memories: titles.enumerated().map { MemoryRefView(id: "m\($0.offset)", title: $0.element) },
            undo: undo ? MemoryUndoView(memoryId: "m0", changeId: "c") : nil,
            undone: undone)
    }

    private func item(_ memory: MemoryLineView?) -> TranscriptItem {
        .tool(
            name: "mcp__aitvaras__aitvaras_memory_save", summary: "", state: .succeeded, reason: nil,
            output: "", outputCut: false, warnings: [], memory: memory)
    }

    func testWordsForEachOperation() {
        XCTAssertEqual(TranscriptLayouts.memoryWords(line(.saved, titles: ["Short answers"])).1, "Saved: Short answers")
        XCTAssertEqual(TranscriptLayouts.memoryWords(line(.changed, titles: [nil])).1, "Changed: Erased")
        XCTAssertEqual(
            TranscriptLayouts.memoryWords(line(.trashed, titles: ["Trip"])).1, "Moved to trash: Trip")
        XCTAssertEqual(TranscriptLayouts.memoryWords(line(.found, titles: ["A", "B", "C"])).1, "Recalled 3 memories")
        XCTAssertEqual(TranscriptLayouts.memoryWords(line(.found, titles: [])).1, "Recalled no memories")
        // Older sensitive saves did not have a receipt.
        XCTAssertEqual(TranscriptLayouts.memoryWords(line(.saved, titles: [])).1, "Saved: a sensitive memory")
    }

    func testUndoGoesToTheCoreOnce() {
        var undone: [MemoryUndoView] = []
        var actions = TranscriptActions()
        actions.undoMemory = { undone.append($0) }
        let layout = TranscriptLayouts.layout(item(line(.saved, titles: ["Short answers"], undo: true)), actions: actions)
        // One quiet line, Undo on it.
        XCTAssertEqual(layout.parts.count, 1)
        guard case .line(let quiet) = layout.parts[0], let button = quiet.button else { return XCTFail("no Undo") }
        XCTAssertEqual(button.title, "Undo")
        button.action()
        XCTAssertEqual(undone, [MemoryUndoView(memoryId: "m0", changeId: "c")])
    }

    func testNoUndoOnceTheMemoryChangedAgain() {
        let layout = TranscriptLayouts.layout(
            item(line(.saved, titles: ["Short answers"], undone: true)), actions: TranscriptActions())
        XCTAssertEqual(layout.parts.count, 1)
        guard case .line(let quiet) = layout.parts[0] else { return XCTFail("not a line") }
        XCTAssertEqual(quiet.trailing?.string, "Undone")
        XCTAssertNil(quiet.button)
    }

    func testApprovedResultShowsTheFactSourceAndActions() {
        var result = line(.saved, titles: ["Tea"], undo: true)
        result.details = MemoryRow(
            id: "m0", title: "Tea", text: "Prefers mint tea.", projectId: nil, projectName: nil,
            source: .agent(agent: "claude", chatId: "chat", chatTitle: "Plan the week"),
            createdMs: 0, changedMs: 0, usedMs: nil, endMs: nil, state: .active, alwaysKnown: true,
            sensitive: true)
        var actions = TranscriptActions()
        var performed: [String] = []
        actions.editMemory = { performed.append("edit " + $0.id) }
        actions.forgetMemory = { performed.append("forget " + $0.id) }
        actions.undoMemory = { performed.append("undo " + $0.changeId) }
        let layout = TranscriptLayouts.layout(item(result), actions: actions)
        guard case .block = layout.style, case .text(let fact) = layout.parts[1],
              case .text(let source) = layout.parts[2], case .buttons(let buttons) = layout.parts[3]
        else { return XCTFail("No full memory card") }
        XCTAssertEqual(fact.string, "Prefers mint tea.")
        XCTAssertEqual(source.string, "From “Plan the week”, always known")
        XCTAssertEqual(buttons.map(\.title), ["Forget", "Edit", "Undo"])
        buttons.forEach { $0.action() }
        XCTAssertEqual(performed, ["forget m0", "edit m0", "undo c"])
    }

    func testReplacedMemoryHasItsOwnUndo() {
        var result = line(.saved, titles: ["New memory"], undo: true)
        let replacement = MemoryUndoView(memoryId: "m1", changeId: "t")
        result.replacements = [MemoryReplacementView(
            memory: MemoryRefView(id: "m1", title: "Old memory"), undo: replacement, undone: false)]
        var tookBack: MemoryUndoView?
        var actions = TranscriptActions()
        actions.undoMemory = { tookBack = $0 }
        let layout = TranscriptLayouts.layout(item(result), actions: actions)
        guard layout.parts.count == 2, case .line(let related) = layout.parts[1] else {
            return XCTFail("No replacement line")
        }
        XCTAssertEqual(related.text.string, "Moved to trash: Old memory")
        related.button?.action()
        XCTAssertEqual(tookBack, replacement)
    }

    func testFoundMemoriesOpenThePage() {
        var opened = false
        var actions = TranscriptActions()
        actions.openMemory = { opened = true }
        let layout = TranscriptLayouts.layout(item(line(.found, titles: ["A", "B"])), actions: actions)
        guard case .line(let quiet) = layout.parts.first, let button = quiet.button else { return XCTFail("no Show") }
        XCTAssertEqual(button.title, "Show")
        button.action()
        XCTAssertTrue(opened)
    }

    func testAToolRowWithoutALineStaysATool() {
        let layout = TranscriptLayouts.layout(item(nil), actions: TranscriptActions())
        guard case .line(let quiet) = layout.parts.first else { return XCTFail("not a line") }
        XCTAssertTrue(quiet.text.string.contains("aitvaras_memory_save"))
        XCTAssertNil(quiet.button)
    }

    /// Undo doesn't make the row taller, and the text makes room for it.
    func testUndoStaysOnTheLine() {
        let long = String(repeating: "A long memory title ", count: 10)
        let plain = TranscriptLayouts.layout(item(line(.saved, titles: [long])), actions: TranscriptActions())
        let withUndo = TranscriptLayouts.layout(item(line(.saved, titles: [long], undo: true)), actions: TranscriptActions())
        XCTAssertEqual(plain.height(width: 600), withUndo.height(width: 600))
        guard case .line(let a) = plain.parts[0], case .line(let b) = withUndo.parts[0] else { return XCTFail("not lines") }
        XCTAssertEqual(a.textWidth(500) - b.textWidth(500), QuietLine.buttonWidth("Undo") + QuietLine.gap, accuracy: 0.5)
    }
}
