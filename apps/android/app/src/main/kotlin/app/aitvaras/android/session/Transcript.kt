package app.aitvaras.android.session

import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.aitvaras_viewmodels.StreamChange
import uniffi.aitvaras_viewmodels.Streaming
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.WindowRequest

/**
 * The app's copy of one chat's window (chat.md, "Long chats stay fast"): the
 * newest rows while it follows the end, or the rows around the one the user
 * scrolled to. A batch changes the state once.
 */
class Transcript(private val request: (WindowRequest) -> Unit) {
    var rows by mutableStateOf<List<TranscriptRow>>(emptyList())
        private set

    /** Rows in the whole chat. */
    var total by mutableStateOf(0L)
        private set

    /** Rows after the window's last one. */
    var newer by mutableStateOf(0L)
        private set
    var live by mutableStateOf<TranscriptLive?>(null)
        private set
    var streaming by mutableStateOf<Streaming?>(null)
        private set
    val hasLoaded get() = live != null

    /** The servers the project's `.mcp.json` lists, while nobody answered the offer to look at them. */
    var listedServers by mutableStateOf<List<String>>(emptyList())

    /** Set when a patch didn't fit; the next reset repairs it. */
    var outOfSync = false
        private set

    /** The window asked for last, so that scrolling doesn't ask twice. */
    private var asked: WindowRequest = tail

    /** The turns whose details the user opened, by their first row. */
    var openDetails by mutableStateOf<Set<ULong>>(emptySet())
        private set

    /** The row Find looks at. It shows also where its turn's details are closed. */
    var found by mutableStateOf<ULong?>(null)

    /** What the list shows of [rows], oldest first. */
    val entries by derivedStateOf { place(rows, openDetails, found) }

    /** The cards among them that wait for the user, oldest first. */
    val waiting by derivedStateOf { entries.mapNotNull { entry -> (entry as? Placed.Row)?.takeIf { it.row.item.waits }?.seq } }

    /** The turn whose box ends the chat, if its last one has any: only that box offers a review. */
    val lastTurn by derivedStateOf {
        if (newer > 0) null
        else (entries.lastOrNull { it is Placed.Panel || (it is Placed.Row && (it.row.item is TranscriptItem.User || it.row.item is TranscriptItem.Handed)) } as? Placed.Panel)?.turn
    }

    fun toggleDetails(turn: ULong) {
        openDetails = if (turn in openDetails) openDetails - turn else openDetails + turn
    }

    /** The keys of a turn's details that show, oldest first: those above its answer, if there are any. */
    fun workOf(turn: ULong): List<Any> {
        if (turn !in openDetails) return emptyList()
        val before = entries.takeWhile { (it as? Placed.Panel)?.turn != turn }
        // The row with the activity is the turn's first.
        val from = before.indexOfLast { it is Placed.Row && it.row.activity != null }
        val rows = before.drop(maxOf(from, 0)).filterIsInstance<Placed.Row>()
        val answer = rows.indexOfLast { !it.row.details }
        val above = rows.take(maxOf(answer, 0)).filter { it.row.details }
        return above.ifEmpty { rows.filter { it.row.details } }.map { it.key }
    }

    val hasOlder get() = rows.isNotEmpty() && rows.first().seq > 1uL

    fun apply(patches: List<TranscriptPatch>) {
        var next = rows
        var stream = streaming
        for (patch in patches) {
            when (patch) {
                is TranscriptPatch.Reset -> {
                    next = patch.rows
                    total = patch.total.toLong()
                    newer = patch.newer.toLong()
                    live = patch.live
                    stream = patch.streaming
                    outOfSync = false
                }
                is TranscriptPatch.Append -> {
                    next = next + patch.rows
                    total = maxOf(total, next.lastOrNull()?.seq?.toLong() ?: 0)
                }
                is TranscriptPatch.Prepend -> next = patch.rows + next
                is TranscriptPatch.TrimFront -> next = trimmed(next, patch.count) { drop(it) }
                is TranscriptPatch.TrimBack -> next = trimmed(next, patch.count) { dropLast(it) }
                is TranscriptPatch.Update -> {
                    val changed = patch.rows.associateBy { it.seq }
                    if (changed.keys.any { seq -> next.none { it.seq == seq } }) outOfSync = true
                    next = next.map { changed[it.seq] ?: it }
                }
                is TranscriptPatch.Counts -> {
                    total = patch.total.toLong()
                    newer = patch.newer.toLong()
                }
                is TranscriptPatch.Live -> live = patch.live
                is TranscriptPatch.Stream -> stream = stream.after(patch.change)
            }
        }
        rows = next
        streaming = stream
    }

    private fun trimmed(rows: List<TranscriptRow>, count: UInt, cut: List<TranscriptRow>.(Int) -> List<TranscriptRow>): List<TranscriptRow> {
        if (count.toLong() > rows.size) outOfSync = true
        return rows.cut(count.toLong().coerceAtMost(rows.size.toLong()).toInt())
    }

    private fun Streaming?.after(change: StreamChange): Streaming? = when (change) {
        is StreamChange.Start -> change.streaming
        is StreamChange.Grow -> {
            if (this == null) outOfSync = true
            Streaming(this?.committed.orEmpty() + change.committed, change.tail)
        }
        is StreamChange.End -> null
    }

    /** Follows the end again. */
    fun toEnd() {
        if (asked !is WindowRequest.Tail) ask(tail)
    }

    /** Loads more of the newest rows, when those that are here don't fill the screen. */
    fun fill() {
        val rows = (asked as? WindowRequest.Tail)?.rows ?: return
        if (hasOlder && this.rows.size >= rows.toInt() && rows < MOST) ask(WindowRequest.Tail(minOf(rows * 2u, MOST)))
    }

    /** Loads the rows around [seq], to go there. */
    fun around(seq: ULong) = ask(WindowRequest.Around(seq, REACH, REACH))

    /**
     * Loads more when the visible rows, [oldest] to [newest], come near an
     * edge of the window, and keeps all of them: the rows of a folded turn
     * take no room, so hundreds can lie between two visible ones, before the
     * first or behind the last.
     */
    fun scrolled(oldest: ULong, newest: ULong) {
        val first = rows.firstOrNull()?.seq ?: return
        val last = rows.last().seq
        val reached = entries.firstOrNull { it.seq > newest }?.let { it.seq - 1uL } ?: last
        val from = entries.lastOrNull { it.seq < oldest }?.let { it.seq + 1uL } ?: first
        val nearStart = hasOlder && from < first + EDGE
        val nearEnd = newer > 0 && reached + EDGE > last
        if (nearStart || nearEnd) {
            val before = REACH + (oldest - minOf(from, oldest)).toUInt()
            ask(WindowRequest.Around(oldest, minOf(before, MOST), REACH + (maxOf(reached, oldest) - oldest).toUInt()))
        }
    }

    private fun ask(window: WindowRequest) {
        if (window == asked) return
        asked = window
        request(window)
    }

    companion object {
        val tail = WindowRequest.Tail(200u)
        private const val REACH = 150u
        private const val EDGE = 20uL

        /** The core sends no more at once. */
        private const val MOST = 2_000u
    }
}
