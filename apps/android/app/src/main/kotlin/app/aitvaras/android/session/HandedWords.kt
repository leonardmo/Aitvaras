package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.TranscriptItem

/**
 * The words of a message the user didn't type. `design/turns.json`, "handed", has the cases; the Mac shows the same
 * (`HandedWords.swift`).
 */
class HandedWords(item: TranscriptItem.Handed) {
    private val start = item.from?.let { "${item.summary} “$it”" } ?: item.summary
    val row = if (item.line.isEmpty()) start else "$start: ${item.line}"
    val note = if (item.edited) "Edited by you" else null

    /** What Show opens: each text under its title. */
    val open = listOf("" to item.text, "Instructions from Aitvaras" to item.instructions).filter { it.second.isNotEmpty() }

    /** The chat it is from. */
    val opens = item.chat.takeIf { item.from != null }
}
