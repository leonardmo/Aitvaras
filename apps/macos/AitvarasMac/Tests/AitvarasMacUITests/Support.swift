import AitvarasCore
import AppKit
import Foundation
@testable import AitvarasMacUI

func row(_ seq: UInt64) -> ActivityRow {
    ActivityRow(
        seq: seq, id: "id-\(seq)", tool: "demo.tidy", summary: "Entry \(seq)", detail: nil,
        outcome: .succeeded, outcomeText: "Ran automatically", projectName: nil,
        createdMs: 1_796_083_200_000)
}

func rows(_ range: ClosedRange<UInt64>) -> [ActivityRow] {
    range.map(row)
}

/// The activity list in an offscreen window, fed patches as the core sends
/// them, with the core's window requests recorded.
@MainActor
final class ListHarness {
    let window: NSWindow
    let controller: ActivityListController
    private(set) var requests: [WindowRequest] = []

    init(width: CGFloat = 600, height: CGFloat = 400) {
        _ = NSApplication.shared
        var record: (WindowRequest) -> Void = { _ in }
        controller = ActivityListController { record($0) }
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height),
            styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.contentView = controller.scrollView
        record = { [unowned self] in requests.append($0) }
        layout()
    }

    var table: NSTableView { controller.tableView }
    var viewport: NSRect { controller.scrollView.contentView.bounds }

    func apply(_ patches: [ActivityPatch]) {
        controller.apply(patches)
        layout()
    }

    func layout() {
        window.contentView?.layoutSubtreeIfNeeded()
    }

    func resize(height: CGFloat) {
        window.setContentSize(NSSize(width: window.contentLayoutRect.width, height: height))
        layout()
    }

    /// What the user does with a trackpad: move the viewport.
    func userScroll(toTop y: CGFloat) {
        let clip = controller.scrollView.contentView
        clip.scroll(to: NSPoint(x: 0, y: y))
        controller.scrollView.reflectScrolledClipView(clip)
        layout()
    }

    var newestRowFullyVisible: Bool {
        guard let newest = controller.window.rows.last else { return true }
        guard let index = controller.index(of: newest.seq) else { return false }
        let row = table.rect(ofRow: index)
        return row.minY >= viewport.minY - 0.5 && row.maxY <= viewport.maxY + 0.5
    }

    /// Where an entry's row sits relative to the viewport's top.
    func position(of seq: UInt64) -> CGFloat? {
        guard let index = controller.index(of: seq) else { return nil }
        return table.rect(ofRow: index).minY - viewport.minY
    }

    var firstVisibleSeq: UInt64? {
        let index = table.row(at: NSPoint(x: 0, y: viewport.minY))
        return controller.items.dropFirst(max(0, index)).lazy.compactMap {
            if case .entry(let seq) = $0 { seq } else { nil }
        }.first
    }
}

/// Stand-ins for the Claude Code and Codex CLIs in a home folder of their
/// own, for a core opened after `init`. Tests with agents need them: CI has
/// no CLI installed, and on a developer's Mac the real ones would act on
/// the real logins.
final class StandInCLIs {
    private let saved: [(name: String, value: String?)]
    private let calls: URL
    private let bin: URL

    init(in directory: URL) throws {
        let home = directory.appendingPathComponent("home", isDirectory: true)
        bin = home.appendingPathComponent("bin", isDirectory: true)
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        calls = home.appendingPathComponent("calls")
        let environment = ProcessInfo.processInfo.environment
        saved = ["PATH", "HOME"].map { ($0, environment[$0]) }
        for cli in ["claude", "codex"] { try answer(cli, "exit 1") }
        setenv("PATH", "\(bin.path):/usr/bin:/bin", 1)
        setenv("HOME", home.path, 1)
    }

    /// What `cli` does from now on: `script` after its call is logged.
    func answer(_ cli: String, _ script: String) throws {
        let url = bin.appendingPathComponent(cli)
        try "#!/bin/sh\necho \"\(cli) $*\" >> \"$HOME/calls\"\n\(script)\n"
            .write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    }

    /// Every call so far, one per line.
    var log: String { (try? String(contentsOf: calls, encoding: .utf8)) ?? "" }

    /// Puts the environment back.
    func remove() {
        for (name, value) in saved {
            if let value { setenv(name, value, 1) } else { unsetenv(name) }
        }
    }
}
