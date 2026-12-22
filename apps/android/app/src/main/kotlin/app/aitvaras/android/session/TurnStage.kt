package app.aitvaras.android.session

import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Duration
import uniffi.aitvaras_viewmodels.ActivityEntry
import uniffi.aitvaras_viewmodels.ActivityKind
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase

val TurnPhase.isActive get() = this == TurnPhase.WORKING || this == TurnPhase.WAITING

val ToolRowState?.isBad get() = this == ToolRowState.FAILED || this == ToolRowState.DENIED

/**
 * What one turn's panel shows on its stage: the Mac's `TurnPanelModel`. The
 * panel runs behind the agent calmly: calls that come faster than views open
 * are shown as one batch (activity-panel.md, "Faster than the animation").
 */
class TurnStage(activity: TurnActivity, private val now: () -> Long = SystemClock::uptimeMillis) {
    /** A tool's place in the tool bar. */
    data class Bubble(val id: ULong, val kind: ActivityKind, val name: String, val label: String, val count: Int = 1, val failed: Boolean = false)

    /** What the stage shows: one call, or several as a batch. */
    data class Live(val calls: List<ActivityEntry>, val opened: Long) {
        val id get() = calls.first().seq
    }

    var activity by mutableStateOf(activity)
        private set
    val bubbles = mutableStateListOf<Bubble>()
    var live by mutableStateOf<Live?>(null)
        private set

    /** The live view on its way into its bubble. */
    var landing by mutableStateOf<Live?>(null)

    /** Since when no call runs. */
    var idleSince by mutableStateOf(now())
        private set
    private val seen = mutableSetOf<ULong>()

    /** Calls not shown yet, with when they arrived. */
    private var waiting = emptyList<Pair<ActivityEntry, Long>>()

    init {
        for (call in activity.entries) if (call.kind != ActivityKind.NARRATION) {
            seen += call.seq
            if (activity.phase.isActive && call.state == ToolRowState.RUNNING) live = Live(live?.calls.orEmpty() + call, now()) else land(listOf(call))
        }
    }

    fun update(next: TurnActivity) {
        activity = next
        val bySeq = next.entries.associateBy { it.seq }
        waiting = waiting.map { (entry, arrived) -> (bySeq[entry.seq] ?: entry) to arrived } +
            next.entries.filter { it.kind != ActivityKind.NARRATION && seen.add(it.seq) }.map { it to now() }
        live = live?.let { shown -> shown.copy(calls = shown.calls.map { bySeq[it.seq] ?: it }) }
        for ((index, bubble) in bubbles.withIndex()) if (!bubble.failed && bySeq[bubble.id]?.state.isBad) bubbles[index] = bubble.copy(failed = true)
        if (!next.phase.isActive) {
            // The turn is over: whatever was still to come only lands.
            land(live?.calls.orEmpty() + waiting.map { it.first })
            live = null
            waiting = emptyList()
        }
    }

    /** Moves the stage on. Returns whether there is more to come. */
    fun step(): Boolean {
        val time = now()
        val shown = live
        val first = waiting.firstOrNull()
        if (shown != null) {
            if (shown.calls.none { it.state == ToolRowState.RUNNING } && time - shown.opened >= T.Duration.liveMinDwell) {
                live = null
                land(shown.calls)
                idleSince = time
                landing = shown
            }
        } else if (first != null) {
            if (waiting.size > 1) open(time)
            else if (time - first.second >= T.Duration.iconOnlyBelow) {
                if (first.first.state != ToolRowState.RUNNING && first.first.detail.isEmpty()) {
                    // Over already, and nothing to see.
                    land(listOf(first.first))
                    waiting = emptyList()
                } else open(time)
            }
        }
        return live != null || waiting.isNotEmpty()
    }

    private fun open(time: Long) {
        live = Live(waiting.map { it.first }, time)
        waiting = emptyList()
    }

    /** One bubble per tool of a batch, with its count. */
    private fun land(calls: List<ActivityEntry>) {
        for (same in calls.groupBy { if (it.kind == ActivityKind.OTHER) it.name else it.kind.name }.values) {
            val first = same.first()
            bubbles += Bubble(first.seq, first.kind, first.name, TurnWords.label(first), same.size, same.any { it.state.isBad })
        }
    }
}

object TurnWords {
    fun name(entry: ActivityEntry) = if (entry.kind == ActivityKind.TERMINAL) "Terminal" else entry.name

    fun label(entry: ActivityEntry) = if (entry.text.isEmpty() || entry.text == entry.name) name(entry) else "${name(entry)}: ${entry.text}"

    /** The panel gets a turn's newest calls only. */
    fun earlier(activity: TurnActivity): String? {
        val missing = activity.calls.toInt() - activity.entries.count { it.kind != ActivityKind.NARRATION }
        return if (missing > 0) "$missing earlier ${if (missing == 1) "call" else "calls"} not shown" else null
    }

    fun title(phase: TurnPhase) = when (phase) {
        TurnPhase.WORKING, TurnPhase.WAITING -> "Working"
        TurnPhase.FINISHED -> "Finished"
        TurnPhase.STOPPED -> "Stopped"
        TurnPhase.FAILED -> "Failed"
    }

    /** The newest sentence. The heading says "Finished" already. */
    fun narration(activity: TurnActivity): String? {
        val text = activity.narration ?: return null
        if (activity.phase != TurnPhase.FINISHED || !text.startsWith(FINISHED)) return text
        return text.removePrefix(FINISHED).trim().replaceFirstChar { it.uppercase() }
    }

    /** The pill's one line: what it is doing, or in short what it did. */
    fun doing(activity: TurnActivity): String = when (activity.phase) {
        TurnPhase.WAITING -> "Waiting for you"
        TurnPhase.WORKING -> narration(activity) ?: activity.thinking?.trim()?.lines()?.lastOrNull { it.isNotBlank() } ?: "Working"
        // This paragraph isn't in the chat, so the pill has to say it is there.
        TurnPhase.FINISHED -> if (activity.narration?.startsWith(FINISHED) == true) narration(activity)!! else done(activity)
        TurnPhase.STOPPED -> "Stopped"
        TurnPhase.FAILED -> "Failed"
    }

    /** "Read 6 files, edited 2". */
    private fun done(activity: TurnActivity): String {
        val calls = activity.entries.filter { it.kind != ActivityKind.NARRATION }
        // Only the newest calls are here: then the parts wouldn't add up.
        if (calls.size.toUInt() < activity.calls || calls.isEmpty()) return count(activity.calls.toInt(), "tool call")
        fun number(kind: ActivityKind) = calls.count { it.kind == kind }
        val read = number(ActivityKind.READ)
        val edited = activity.files.toInt()
        val parts = listOfNotNull(
            if (read > 0) "read ${count(read, "file")}" else null,
            if (edited > 0) "edited " + (if (read > 0) "$edited" else count(edited, "file")) else null,
            number(ActivityKind.TERMINAL).takeIf { it > 0 }?.let { "ran ${count(it, "command")}" },
            number(ActivityKind.SEARCH).takeIf { it > 0 }?.let { count(it, "search", "searches") },
            number(ActivityKind.WEB).takeIf { it > 0 }?.let { "opened ${count(it, "page")}" },
        )
        return parts.take(3).joinToString(", ").replaceFirstChar { it.uppercase() }.ifEmpty { count(calls.size, "tool call") }
    }

    fun batch(calls: List<ActivityEntry>): String {
        val size = calls.size
        return when (calls.map { it.kind }.distinct().singleOrNull()) {
            ActivityKind.READ -> "Reading $size files"
            ActivityKind.EDIT -> "Editing $size files"
            ActivityKind.SEARCH -> "$size searches"
            ActivityKind.TERMINAL -> "$size commands"
            else -> "$size calls"
        }
    }

    fun count(number: Int, one: String, more: String = "${one}s") = if (number == 1) "1 $one" else "$number $more"

    private const val FINISHED = "Finished:"
}
