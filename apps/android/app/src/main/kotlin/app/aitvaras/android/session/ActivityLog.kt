package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.aitvaras_viewmodels.ActivityPatch
import uniffi.aitvaras_viewmodels.ActivityRow
import uniffi.aitvaras_viewmodels.WindowRequest

/** This phone's activity log: a window of it, moved with [toEnd] and [around]. */
class ActivityLog(private val request: (WindowRequest) -> Unit) {
    var rows by mutableStateOf<List<ActivityRow>>(emptyList())
        private set
    var total by mutableStateOf(0L)
        private set

    /** Entries after the window's last one. */
    var newer by mutableStateOf(0L)
        private set
    var hasLoaded by mutableStateOf(false)
        private set

    /** Set when a patch didn't fit; the next reset repairs it. */
    var outOfSync = false
        private set
    private var asked: WindowRequest = tail

    fun apply(patches: List<ActivityPatch>) {
        var next = rows
        for (patch in patches) {
            when (patch) {
                is ActivityPatch.Reset -> {
                    next = patch.rows
                    total = patch.total.toLong()
                    newer = patch.newer.toLong()
                    outOfSync = false
                }
                is ActivityPatch.Append -> next = next + patch.rows
                is ActivityPatch.Prepend -> next = patch.rows + next
                is ActivityPatch.TrimFront -> next = next.drop(fitting(patch.count, next))
                is ActivityPatch.TrimBack -> next = next.dropLast(fitting(patch.count, next))
                is ActivityPatch.Counts -> {
                    total = patch.total.toLong()
                    newer = patch.newer.toLong()
                }
            }
        }
        rows = next
        hasLoaded = true
    }

    private fun fitting(count: UInt, rows: List<ActivityRow>): Int {
        if (count.toLong() > rows.size) outOfSync = true
        return count.toLong().coerceAtMost(rows.size.toLong()).toInt()
    }

    fun toEnd() = ask(tail)

    fun around(seq: ULong) = ask(WindowRequest.Around(seq, REACH, REACH))

    private fun ask(window: WindowRequest) {
        if (window == asked) return
        asked = window
        request(window)
    }

    companion object {
        val tail = WindowRequest.Tail(200u)
        private const val REACH = 150u
    }
}
