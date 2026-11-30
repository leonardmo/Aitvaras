import Foundation

/// Find in the open chat (#84). Matches come from the stored entries, not the
/// views, so rows that aren't built yet (or sit in a folded panel) are found too.
public enum ChatFind {
    public struct Match: Equatable, Sendable {
        public let entryID: UUID
        /// The transcript row that shows the entry (an activity panel for tools).
        public let rowID: AgentTranscriptRow.ID
        public let occurrence: Int
    }

    public struct Options: Equatable, Sendable {
        public var includeTools = false
        public var matchCase = false
        public init(includeTools: Bool = false, matchCase: Bool = false) {
            self.includeTools = includeTools; self.matchCase = matchCase
        }
        public var compareOptions: String.CompareOptions {
            matchCase ? [] : [.caseInsensitive, .diacriticInsensitive]
        }
    }

    static let messageKinds: Set<String> = ["user", "assistant", "continued"]

    public static func matches(in rows: [AgentTranscriptRow], query: String, options: Options = .init()) -> [Match] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return [] }
        var result: [Match] = []
        func scan(_ entry: AgentTranscriptEntry, row: AgentTranscriptRow.ID) {
            guard messageKinds.contains(entry.kind) || options.includeTools else { return }
            let count = occurrences(of: needle, in: entry.text, options: options.compareOptions)
            for index in 0..<count { result.append(.init(entryID: entry.id, rowID: row, occurrence: index)) }
        }
        for row in rows {
            switch row {
            case .entry(let entry): scan(entry, row: row.id)
            case .activity(_, let entries, _): entries.forEach { scan($0, row: row.id) }
            }
        }
        return result
    }

    public static func occurrences(of needle: String, in text: String, options: String.CompareOptions) -> Int {
        ranges(of: needle, in: text, options: options).count
    }

    public static func ranges(of needle: String, in text: String, options: String.CompareOptions) -> [Range<String.Index>] {
        guard !needle.isEmpty else { return [] }
        var found: [Range<String.Index>] = [], start = text.startIndex
        while start < text.endIndex, let range = text.range(of: needle, options: options, range: start..<text.endIndex) {
            found.append(range)
            start = range.upperBound
        }
        return found
    }
}
