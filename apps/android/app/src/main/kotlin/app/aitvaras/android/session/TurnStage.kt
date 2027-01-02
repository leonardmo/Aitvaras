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
import uniffi.aitvaras_viewmodels.ActivityStepState
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.StuckKind
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase
import uniffi.aitvaras_viewmodels.TurnStuck

val TurnPhase.isActive get() = this == TurnPhase.WORKING || this == TurnPhase.WAITING

val ToolRowState?.isBad get() = this == ToolRowState.FAILED || this == ToolRowState.DENIED

/**
 * What one turn's panel shows on its stage: the Mac's `TurnPanelModel`. The
 * panel runs behind the agent calmly: calls that come faster than views open
 * are shown as one batch (activity-panel.md, "Faster than the animation").
 */
class TurnStage(activity: TurnActivity, private val memory: PanelMemory = PanelMemory(), private val now: () -> Long = SystemClock::uptimeMillis) {
    /** A tool's place in the tool bar; [arrived] is when it came, unless it was there from the start. */
    data class Bubble(
        val id: ULong, val kind: ActivityKind, val name: String, val label: String, val count: Int = 1, val failed: Boolean = false, val arrived: Long? = null,
    ) {
        /** On the terminal's ground, as its live view was. */
        val dark get() = kind == ActivityKind.TERMINAL
    }

    /** What the stage shows: one call, or several as a batch. */
    data class Live(val calls: List<ActivityEntry>, val opened: Long) {
        val id get() = calls.first().seq
        val dark get() = calls.all { it.kind == ActivityKind.TERMINAL }
    }

    var activity by mutableStateOf(activity)
        private set
    val bubbles = mutableStateListOf<Bubble>()
    var live by mutableStateOf<Live?>(null)
        private set

    /** The live view on its way into its bubble. */
    var landing by mutableStateOf<Live?>(null)
    private var landed = 0L

    /** Whether [landing] just began. One from while the panel was the pill or off screen isn't played later. */
    val lands get() = landing != null && now() - landed < NEW_FOR

    /** Since when no call runs. */
    var idleSince by mutableStateOf(memory.idleSince(activity) ?: now())
        private set
    private val seen = mutableSetOf<ULong>()

    /** The bubble of each call that has landed. */
    private val bubbleOf = mutableMapOf<ULong, ULong>()

    /** Calls not shown yet, with when they arrived. */
    private var waiting = emptyList<Pair<ActivityEntry, Long>>()

    init {
        for (call in activity.entries) if (call.kind != ActivityKind.NARRATION) {
            seen += call.seq
            if (activity.phase.isActive && call.state == ToolRowState.RUNNING) live = Live(live?.calls.orEmpty() + call, now()) else land(listOf(call), null)
        }
        remember()
    }

    private fun remember() {
        // A call that waited for approval has landed and still runs.
        val busy = live != null || waiting.isNotEmpty() ||
            activity.entries.any { it.state == ToolRowState.RUNNING || it.state == ToolRowState.WAITING_FOR_APPROVAL }
        memory.idle(activity, idleSince.takeIf { !busy })
    }

    fun update(next: TurnActivity) {
        val held = activity.entries.filter { it.state == ToolRowState.WAITING_FOR_APPROVAL && it.seq in bubbleOf }.map { it.seq }.toSet()
        activity = next
        val bySeq = next.entries.associateBy { it.seq }
        waiting = waiting.map { (entry, arrived) -> (bySeq[entry.seq] ?: entry) to arrived } +
            next.entries.filter { it.kind != ActivityKind.NARRATION && seen.add(it.seq) }.map { it to now() }
        // One the user allowed after its view had landed gets a view again.
        for (call in next.entries) if (call.seq in held && live?.calls?.none { it.seq == call.seq } != false) {
            if (call.state == ToolRowState.RUNNING) waiting = waiting + (call to now())
            else if (call.state != ToolRowState.WAITING_FOR_APPROVAL) idleSince = now()
        }
        live = live?.let { shown -> shown.copy(calls = shown.calls.map { bySeq[it.seq] ?: it }) }
        markFailed(next.entries)
        if (!next.phase.isActive) {
            // The turn is over: whatever was still to come only lands.
            land(live?.calls.orEmpty() + waiting.map { it.first }, now())
            live = null
            waiting = emptyList()
        }
        remember()
    }

    /** Moves the stage on. Returns whether there is more to come. */
    fun step(): Boolean {
        val time = now()
        val shown = live
        val first = waiting.firstOrNull()
        if (shown != null) {
            if (shown.calls.none { it.state == ToolRowState.RUNNING } && time - shown.opened >= T.Duration.liveMinDwell) {
                live = null
                land(shown.calls, time)
                idleSince = time
                remember()
                landing = shown
                landed = time
            }
        } else if (first != null) {
            if (waiting.size > 1) open(time)
            else if (time - first.second >= T.Duration.iconOnlyBelow) {
                if (first.first.state != ToolRowState.RUNNING && first.first.detail.isEmpty()) {
                    // Over already, and nothing to see.
                    land(listOf(first.first), time)
                    waiting = emptyList()
                    idleSince = time
                    remember()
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
    private fun land(calls: List<ActivityEntry>, arrived: Long?) {
        markFailed(calls)
        // One that waited for approval has its bubble already.
        for (same in calls.filter { it.seq !in bubbleOf }.groupBy { if (it.kind == ActivityKind.OTHER) it.name else it.kind.name }.values) {
            val first = same.first()
            for (call in same) bubbleOf[call.seq] = first.seq
            bubbles += Bubble(first.seq, first.kind, first.name, TurnWords.label(first), same.size, same.any { it.state.isBad }, arrived)
        }
    }

    /** The place of the bubble that [shown] lands in: the last one, unless it had one already. */
    fun homeOf(shown: Live) = bubbles.indexOfFirst { it.id == bubbleOf[shown.id] }.takeIf { it >= 0 } ?: bubbles.lastIndex

    private fun markFailed(calls: List<ActivityEntry>) {
        val bad = calls.filter { it.state.isBad }.mapNotNull { bubbleOf[it.seq] }.toSet()
        for ((index, bubble) in bubbles.withIndex()) if (!bubble.failed && bubble.id in bad) bubbles[index] = bubble.copy(failed = true)
    }

    /**
     * Whether [bubble] still animates in. What came while nobody looked at the panel is simply there
     * (activity-panel.md, "Once, and only while it is watched").
     */
    fun isNew(bubble: Bubble) = bubble.arrived != null && now() - bubble.arrived < NEW_FOR

    private companion object {
        const val NEW_FOR = 500L
    }
}

/** How one chat's running turn shows its panel, kept while the chat isn't on screen. */
class PanelMemory {
    private var turn: ULong? = null
    private var open = false
    private var idle: Pair<UInt, Long?>? = null

    /** The core's row numbers are missing for older peers. */
    private fun key(activity: TurnActivity) = activity.startedMs ?: activity.first

    /** Whether the user left the panel open; null when nobody knows. */
    fun isOpen(activity: TurnActivity): Boolean? = if (activity.phase.isActive && turn == key(activity)) open else null

    fun opened(activity: TurnActivity, isOpen: Boolean) {
        if (begins(activity)) open = isOpen
    }

    /** Since when no call runs. Calls that ran or came since then ended at a time nobody told. */
    fun idleSince(activity: TurnActivity): Long? = idle?.takeIf { turn == key(activity) && it.first == activity.calls }?.second

    /** [since] is null while a call runs. */
    fun idle(activity: TurnActivity, since: Long?) {
        if (begins(activity)) idle = activity.calls to since
    }

    /** Only a running turn is remembered. Another one starts as the pill again. */
    private fun begins(activity: TurnActivity): Boolean {
        if (!activity.phase.isActive) return false
        if (turn != key(activity)) {
            turn = key(activity)
            open = false
            idle = null
        }
        return true
    }
}

/** Why the running turn doesn't get on (chat.md, "Is it really working?"). */
val TurnActivity.stopsBy: TurnStuck? get() = if (phase == TurnPhase.WORKING) stuck else null

/** Only a silent agent needs the user. */
val TurnActivity.offersStop get() = stopsBy?.kind == StuckKind.SILENT

/** "0:07", "62:30". */
fun clock(ms: Long): String {
    val seconds = (ms / 1000).coerceAtLeast(0)
    return "%d:%02d".format(seconds / 60, seconds % 60)
}

/** What the panel, the pill and the summary say: the same as the Mac's `TurnPanelModel`. */
object TurnWords {
    /** Until a call shows how long it runs. */
    private const val LONG_CALL = 10_000L
    private const val FINISHED = "Finished:"

    /** "Searched the web", "Terminal", "add_event (calendar)". */
    fun name(entry: ActivityEntry) = entry.label ?: if (entry.kind == ActivityKind.TERMINAL) "Terminal" else ToolNames.plain(entry.name)

    fun label(entry: ActivityEntry) = if (entry.text.isEmpty() || entry.text == entry.name) name(entry) else "${name(entry)}: ${entry.text}"

    /** What came of a call, in a few words. */
    fun outcome(entry: ActivityEntry) = when (entry.state) {
        ToolRowState.FAILED -> "failed"
        ToolRowState.DENIED -> "denied"
        ToolRowState.NOT_RUN -> "not run"
        ToolRowState.WAITING_FOR_APPROVAL -> "waiting for you"
        else -> entry.result
    }

    /** "No sign of life for 2:14" counts, so it needs the time. */
    fun title(activity: TurnActivity, now: Long): String {
        activity.stopsBy?.let { return it.note ?: "No sign of life for ${clock(now - it.sinceMs.toLong())}" }
        return when (activity.phase) {
            TurnPhase.WORKING -> "Working"
            TurnPhase.WAITING -> "Waiting for you"
            TurnPhase.FINISHED -> "Finished"
            TurnPhase.STOPPED -> "Stopped"
            TurnPhase.FAILED -> "Failed"
        }
    }

    /** The newest sentence. The heading says "Finished" already. */
    fun narration(activity: TurnActivity): String? {
        val text = activity.narration ?: return null
        if (activity.phase != TurnPhase.FINISHED || !text.startsWith(FINISHED)) return text
        return text.removePrefix(FINISHED).trim().replaceFirstChar { it.uppercase() }
    }

    /** The pill's sentence. Nothing where the title says it all. */
    fun doing(activity: TurnActivity): String? = if (activity.phase == TurnPhase.WAITING || activity.stopsBy != null) null else narration(activity)

    /** The time the agent worked, without the time it waited for the user; null when it isn't known. */
    fun elapsed(activity: TurnActivity, now: Long): String? =
        activity.startedMs?.let { clock((activity.stoppedMs?.toLong() ?: now) - it.toLong() - activity.waitedMs.toLong()) }

    /** "2 of 5  1:04". Nothing counts beside "No sign of life for". */
    fun meta(activity: TurnActivity, now: Long): String {
        val steps = activity.steps
        return listOfNotNull(
            if (steps.isEmpty()) null else "${steps.count { it.state == ActivityStepState.DONE }} of ${steps.size}",
            if (activity.stopsBy == null) elapsed(activity, now) else null,
        ).joinToString("  ")
    }

    /** How long a call has been running, once that is worth telling. */
    fun runningTime(call: ActivityEntry, activity: TurnActivity, now: Long): String? {
        val started = activity.startedMs ?: return null
        val at = call.at ?: return null
        val time = now - started.toLong() - at.toLong() * 1000
        return if (call.state == ToolRowState.RUNNING && time >= LONG_CALL) clock(time) else null
    }

    /** The call that runs now and its time, once that is worth telling. */
    fun runningCall(activity: TurnActivity, now: Long): Pair<String, String>? {
        if (activity.phase != TurnPhase.WORKING) return null
        val call = activity.entries.lastOrNull { it.kind != ActivityKind.NARRATION && it.state == ToolRowState.RUNNING } ?: return null
        return runningTime(call, activity, now)?.let { label(call) to it }
    }

    /** The last calls, oldest first, for the stage while the model tells nothing of its thinking. */
    fun recentCalls(activity: TurnActivity) = activity.entries.filter { it.kind != ActivityKind.NARRATION && it.state != ToolRowState.RUNNING }.takeLast(4)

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

    fun count(number: Int, one: String) = if (number == 1) "1 $one" else "$number ${one}s"
}

object ToolNames {
    /** "mcp__calendar__add_event" is "add_event (calendar)". */
    fun plain(tool: String): String {
        val parts = tool.split("__")
        if (parts.size < 3 || parts[0] != "mcp") return tool
        return "${parts.drop(2).joinToString("__")} (${parts[1]})"
    }
}
