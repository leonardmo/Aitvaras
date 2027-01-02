package app.aitvaras.android.session

/**
 * A dictated word that was written as a term of its chat (composer.md, "Dictation"), for as long as it stands in the
 * message as it was put in: from [start] to [end], before which [heard] is what undoing it puts back.
 */
data class CorrectedTerm(val start: Int, val end: Int, val heard: String)

/** Where they are once [old] became [new]. Edited ones are gone. */
internal fun List<CorrectedTerm>.following(old: String, new: String): List<CorrectedTerm> {
    if (isEmpty()) return this
    val most = minOf(old.length, new.length)
    var start = 0
    while (start < most && old[start] == new[start]) start++
    var same = 0
    while (same < most - start && old[old.length - 1 - same] == new[new.length - 1 - same]) same++
    return replacing(start, old.length - same, new.length - same - start, new)
}

/** The same where the edit is known: from [start] to [end] it became [length] long, and the message is now [text]. */
internal fun List<CorrectedTerm>.replacing(start: Int, end: Int, length: Int, text: String): List<CorrectedTerm> {
    val moved = length - (end - start)
    fun inWord(at: Int) = text.getOrNull(at)?.isLetterOrDigit() == true
    return mapNotNull {
        when {
            it.end <= start -> it
            it.start >= end -> it.copy(start = it.start + moved, end = it.end + moved)
            else -> null
        }
        // A letter typed right beside it makes it another word.
    }.filterNot { inWord(it.start - 1) || inWord(it.end) }
}
