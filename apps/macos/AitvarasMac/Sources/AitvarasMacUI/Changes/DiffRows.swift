import Foundation

/// One line of a unified diff, numbered as the Changes view shows it.
struct DiffRow: Equatable {
    enum Kind: Equatable { case context, added, removed, hunk }

    let kind: Kind
    /// In the old and the new file; `nil` where the line has no place there.
    let old: Int?
    let new: Int?
    let text: String

    /// The sign column; it carries the meaning, so color is never the only cue.
    var sign: String {
        switch kind {
        case .added: "+"
        case .removed: "−"
        case .context, .hunk: ""
        }
    }

    /// The rows of `diff` (git's unified format). File headers are left out;
    /// each hunk starts with its `@@` line.
    static func parse(_ diff: String) -> [DiffRow] {
        var rows: [DiffRow] = []
        var old = 0
        var new = 0
        var inHunk = false
        for line in diff.split(separator: "\n", omittingEmptySubsequences: false) {
            if line.hasPrefix("@@") {
                let numbers = Self.hunkStart(line)
                old = numbers.old
                new = numbers.new
                inHunk = true
                rows.append(DiffRow(kind: .hunk, old: nil, new: nil, text: String(line)))
                continue
            }
            guard inHunk else { continue }
            if line.hasPrefix("+") {
                rows.append(DiffRow(kind: .added, old: nil, new: new, text: String(line.dropFirst())))
                new += 1
            } else if line.hasPrefix("-") {
                rows.append(DiffRow(kind: .removed, old: old, new: nil, text: String(line.dropFirst())))
                old += 1
            } else if line.hasPrefix(" ") {
                rows.append(DiffRow(kind: .context, old: old, new: new, text: String(line.dropFirst())))
                old += 1
                new += 1
            } else if line.hasPrefix("…") {
                // The device cut a long diff here and says so.
                rows.append(DiffRow(kind: .hunk, old: nil, new: nil, text: String(line)))
            } else if line.hasPrefix("diff ") {
                // The next file's header.
                inHunk = false
            }
            // "\ No newline at end of file" and the empty last line add nothing.
        }
        return rows
    }

    /// "@@ -12,7 +12,9 @@ title" → (12, 12).
    private static func hunkStart(_ line: Substring) -> (old: Int, new: Int) {
        func start(after marker: Character) -> Int {
            guard let range = line.firstIndex(of: marker) else { return 1 }
            let digits = line[line.index(after: range)...].prefix { $0.isNumber }
            return Int(digits) ?? 1
        }
        return (start(after: "-"), start(after: "+"))
    }
}
