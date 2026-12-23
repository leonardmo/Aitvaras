package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** The edits every keyed screen of the core sends (D29), applied in order. */
sealed interface ListEdit<out Row> {
    data class Reset<Row>(val rows: List<Row>) : ListEdit<Row>
    data class Insert<Row>(val index: Int, val row: Row) : ListEdit<Row>
    data class Remove(val index: Int) : ListEdit<Nothing>
    data class Update<Row>(val index: Int, val row: Row) : ListEdit<Row>
}

/** The app's copy of a keyed screen. A batch changes [rows] once. */
class KeyedList<Row> {
    var rows by mutableStateOf<List<Row>>(emptyList())
        private set

    /** False until the first batch; the core always starts with a reset. */
    var hasLoaded by mutableStateOf(false)
        private set

    /**
     * Set when an edit didn't fit the list. That is a bug in the core; the
     * list keeps what it has and the next reset repairs it.
     */
    var outOfSync = false
        private set

    fun apply(edits: List<ListEdit<Row>>) {
        val next = rows.toMutableList()
        for (edit in edits) {
            when (edit) {
                is ListEdit.Reset -> {
                    next.clear()
                    next.addAll(edit.rows)
                    outOfSync = false
                }
                is ListEdit.Insert -> if (edit.index in 0..next.size) next.add(edit.index, edit.row) else outOfSync = true
                is ListEdit.Remove -> if (edit.index in next.indices) next.removeAt(edit.index) else outOfSync = true
                is ListEdit.Update -> if (edit.index in next.indices) next[edit.index] = edit.row else outOfSync = true
            }
        }
        rows = next
        hasLoaded = true
    }
}
