import AitvarasCore
import Foundation

/// The words of a message the user didn't type. `design/turns.json`,
/// "handed", has the cases; the phone shows the same (`HandedWords.kt`).
struct HandedWords {
    var summary: String
    var from: String?
    var chat: String?
    var line: String
    var text: String
    var instructions: String
    var edited: Bool

    private var start: String { from.map { "\(summary) “\($0)”" } ?? summary }

    var row: String { line.isEmpty ? start : "\(start): \(line)" }

    /// Where the chat's name is in `row`.
    var name: NSRange? {
        from.map { NSRange(location: (summary as NSString).length + 2, length: ($0 as NSString).length) }
    }

    var note: String? { edited ? "Edited by you" : nil }

    /// What Show opens: each text under its title.
    var open: [(title: String, text: String)] {
        [("", text), ("Instructions from Aitvaras", instructions)].filter { !$0.1.isEmpty }
    }

    /// The chat the name leads to.
    var opens: String? { from == nil ? nil : chat }

    /// Whether a row is what a turn answers: the user's message, or one from
    /// somebody else.
    static func startsTurn(_ item: TranscriptItem) -> Bool {
        switch item {
        case .user, .handed: true
        default: false
        }
    }
}
