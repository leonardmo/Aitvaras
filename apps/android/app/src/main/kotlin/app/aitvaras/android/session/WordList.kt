package app.aitvaras.android.session

/** What may be added to a list of words for dictation. */
object WordList {
    private val space = Regex("\\s+")

    fun trimmed(typed: String) = typed.trim().replace(space, " ")

    fun problem(typed: String, words: List<String>, most: Int, maxLength: Int): String? {
        val word = trimmed(typed)
        val length = word.codePointCount(0, word.length)
        return when {
            word in words -> "This word is there already."
            words.size >= most -> "At most $most words."
            length < 2 -> "At least 2 characters."
            length > maxLength -> "At most $maxLength characters."
            word.none { it.isLetterOrDigit() } -> "A word needs a letter or a number."
            else -> null
        }
    }
}
