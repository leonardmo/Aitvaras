import AitvarasCore
import Foundation

/// A dictated word that was written as a term of its chat (composer.md,
/// "Dictation"), for as long as it stands in the message as it was put in.
struct CorrectedTerm: Equatable, Identifiable {
    let id = UUID()
    /// In the message, in UTF-16.
    var range: NSRange
    /// What undoing it puts back.
    let heard: String
}

extension [CorrectedTerm] {
    /// Where they are once `old` became `new`. Edited ones are gone.
    func following(_ old: String, to new: String) -> [CorrectedTerm] {
        guard !isEmpty else { return [] }
        let (old, new) = (Array<UInt16>(old.utf16), Array<UInt16>(new.utf16))
        let most = Swift.min(old.count, new.count)
        var start = 0
        while start < most, old[start] == new[start] { start += 1 }
        var end = 0
        while end < most - start, old[old.count - 1 - end] == new[new.count - 1 - end] { end += 1 }
        return replacing(
            NSRange(location: start, length: old.count - end - start), with: new.count - end - start,
            in: String(decoding: new, as: UTF16.self) as NSString)
    }

    /// The same where the edit is known: `range` became `length` long, and
    /// the message is now `text`.
    func replacing(_ range: NSRange, with length: Int, in text: NSString) -> [CorrectedTerm] {
        compactMap { term in
            var term = term
            if NSMaxRange(term.range) > range.location {
                // Behind the edit, or in it.
                guard term.range.location >= NSMaxRange(range) else { return nil }
                term.range.location += length - range.length
            }
            // A letter typed right beside it makes it another word.
            return text.isPartOfWord(at: term.range.location - 1) || text.isPartOfWord(at: NSMaxRange(term.range))
                ? nil : term
        }
    }
}

private extension NSString {
    func isPartOfWord(at index: Int) -> Bool {
        guard index >= 0, index < length, let scalar = Unicode.Scalar(character(at: index)) else { return false }
        return CharacterSet.alphanumerics.contains(scalar)
    }
}
