import AppKit

/// Reports keyboard scrolling as the user's, and selects text across rows
/// (T1, `TranscriptSelection`).
final class TranscriptTableView: NSTableView {
    var onUserKey: (() -> Void)?
    /// The row's `seq`.
    var seqOfRow: (Int) -> UInt64? = { _ in nil }
    /// A row's text, as its view draws it; nil outside the window.
    var fieldsOfRow: (UInt64) -> [TranscriptSelection.Field]? = { _ in nil }
    let selection = TranscriptSelection()
    var pasteboard = NSPasteboard.general

    override func keyDown(with event: NSEvent) {
        if event.charactersIgnoringModifiers == " ",
           event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty,
           let caret = selection.caret, let fields = fieldsOfRow(caret.seq), fields.indices.contains(caret.field),
           let path = FilePreview.path(in: fields[caret.field].text, at: caret.index) {
            return FilePreview.open(path)
        }
        super.keyDown(with: event)
        onUserKey?()
    }

    // MARK: Selecting text

    /// Takes the clicks on text: a field would select only inside itself.
    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        guard let event = NSApp.currentEvent,
              event.type == .leftMouseDown || event.type == .rightMouseDown,
              let field = hit as? NSTextField, field.isSelectable, !field.isEditable,
              field.isDescendant(of: self)
        else { return hit }
        return self
    }

    /// A click clears the selection, a drag selects from the nearest text,
    /// also when it starts beside it. Two clicks take the word, three the
    /// paragraph; ⇧ selects from the last click. A click on a link opens it.
    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let point = convert(event.locationInWindow, from: nil)
        let unit: TranscriptSelection.Unit = switch event.clickCount {
        case ...1: .character
        case 2: .word
        default: .field
        }
        guard let start = place(at: point, unit: unit) else { return selection.clear() }
        let extends = event.modifierFlags.contains(.shift)
        if extends {
            selection.move(to: start.start) { fieldsOfRow($0) != nil }
        } else {
            selection.start(at: start.start, to: start.end)
        }
        showSelection()
        let link = event.clickCount == 1 && !extends ? link(at: point) : nil
        if track(from: event, unit: unit) { return }
        if let link { link.field.open(link.link) }
    }

    /// Follows the drag until the button is up, scrolling on while the
    /// pointer is held past an edge. Returns whether it moved.
    private func track(from event: NSEvent, unit: TranscriptSelection.Unit) -> Bool {
        guard let window else { return false }
        NSEvent.startPeriodicEvents(afterDelay: 0.05, withPeriod: 0.03)
        defer { NSEvent.stopPeriodicEvents() }
        var last = event
        var moved = false
        while let next = window.nextEvent(matching: [.leftMouseDragged, .leftMouseUp, .periodic]) {
            if next.type == .leftMouseUp { break }
            if next.type == .leftMouseDragged {
                last = next
                let from = event.locationInWindow, to = next.locationInWindow
                // A click that shakes is still a click.
                if hypot(to.x - from.x, to.y - from.y) > 3 { moved = true }
            }
            guard moved else { continue }
            let scrolled = autoscroll(with: last)
            guard scrolled || next.type == .leftMouseDragged,
                  let focus = place(at: convert(last.locationInWindow, from: nil), unit: unit) else { continue }
            selection.extend(to: focus.start, focus.end)
            showSelection()
        }
        return moved
    }

    /// Marks the selection in the rows on screen. After every change to
    /// them: rows are drawn anew as they scroll in, stream or update.
    func showSelection() {
        guard !selection.isEmpty else { return selection.apply([]) }
        selection.apply(visibleFields().map { ($0.seq, $0.fields) })
    }

    @objc func copy(_ sender: Any?) {
        let text = selection.text(fields: fieldsOfRow)
        guard !text.isEmpty else { return }
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(copy(_:)) { return !selection.isEmpty }
        return super.validateUserInterfaceItem(item)
    }

    /// Right click: Copy, for the selection or else the word there.
    override func menu(for event: NSEvent) -> NSMenu? {
        window?.makeFirstResponder(self)
        if selection.isEmpty, let word = place(at: convert(event.locationInWindow, from: nil), unit: .word) {
            selection.start(at: word.start, to: word.end)
            showSelection()
        }
        guard !selection.isEmpty else { return nil }
        let menu = NSMenu()
        menu.addItem(withTitle: "Copy", action: #selector(copy(_:)), keyEquivalent: "").target = self
        return menu
    }

    /// The visible rows' text fields, in reading order.
    func visibleFields() -> [(seq: UInt64, fields: [NSTextField])] {
        let rows = self.rows(in: visibleRect)
        guard rows.length > 0 else { return [] }
        return (rows.location..<(rows.location + rows.length)).compactMap { row in
            guard let seq = seqOfRow(row), let cell = view(atColumn: 0, row: row, makeIfNecessary: true) else {
                return nil
            }
            cell.layoutSubtreeIfNeeded()
            return (seq, Self.fields(in: cell))
        }
    }

    /// Selectable text in the order the parts are drawn: the order of
    /// `RowLayout.fields`. A list marker is before its text.
    private static func fields(in view: NSView) -> [NSTextField] {
        if let row = view as? TranscriptRowView { return row.partViews.flatMap(fields) }
        if let part = view as? MarkdownPartView {
            return [part.markerLabel].compactMap { $0 } + fields(in: part.content)
        }
        if let field = view as? NSTextField { return field.isSelectable && !field.isEditable ? [field] : [] }
        // Hosted SwiftUI (cards, tiles) selects its own text.
        guard view is QuietLineView || view is CodeBlockView || view is MathBlockView || view is TableBlockView
        else { return [] }
        return view.subviews.flatMap(fields)
    }

    /// The text at `point` (in the table), or the nearest in reading order
    /// when it's between or beside fields.
    private func place(
        at point: NSPoint, unit: TranscriptSelection.Unit
    ) -> (start: TranscriptSelection.Position, end: TranscriptSelection.Position)? {
        typealias Position = TranscriptSelection.Position
        var best: (distance: CGFloat, side: CGFloat, seq: UInt64, ordinal: Int, field: NSTextField)?
        for entry in visibleFields() {
            for (ordinal, field) in entry.fields.enumerated() {
                let frame = convert(field.bounds, from: field)
                // The nearest line first, then the nearest cell in it.
                let distance = max(0, frame.minY - point.y, point.y - frame.maxY)
                let side = max(0, frame.minX - point.x, point.x - frame.maxX)
                if best.map({ (distance, side) < ($0.distance, $0.side) }) ?? true {
                    best = (distance, side, entry.seq, ordinal, field)
                }
            }
        }
        guard let best else { return nil }
        let field = best.field
        let index = TranscriptSelection.index(in: field, at: field.convert(point, from: self))
        let text = field.attributedStringValue
        let range: NSRange = switch unit {
        case .character: NSRange(location: index, length: 0)
        case .word where text.length > 0: text.doubleClick(at: min(index, text.length - 1))
        case .word, .field: NSRange(location: 0, length: text.length)
        }
        return (
            Position(seq: best.seq, field: best.ordinal, index: range.location),
            Position(seq: best.seq, field: best.ordinal, index: NSMaxRange(range)))
    }

    private func link(at point: NSPoint) -> (field: FileLinkField, link: Any)? {
        for case let field as FileLinkField in visibleFields().flatMap(\.fields) {
            if let link = TranscriptSelection.link(in: field, at: field.convert(point, from: self)) {
                return (field, link)
            }
        }
        return nil
    }
}
