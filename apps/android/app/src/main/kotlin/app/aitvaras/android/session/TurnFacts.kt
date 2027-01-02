package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.ActivityStepState
import uniffi.aitvaras_viewmodels.CheckResult
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase

/** A line of a turn's summary (activity-panel.md, "The box"), the same as the Mac's `TurnSummary.Fact`. */
data class Fact(val kind: Kind, val text: String, val added: UInt? = null, val removed: UInt? = null) {
    enum class Kind { FILES, FILE, PASSED, FAILED, UNKNOWN, ALERT, WARNED, OPEN, MEMORY }
}

/** The box: green, amber when something is open or waits for the user, or neutral for a turn that didn't finish. */
enum class BoxTint { GREEN, AMBER, NEUTRAL }

object TurnFacts {
    fun tint(activity: TurnActivity) = if (activity.phase != TurnPhase.FINISHED) BoxTint.NEUTRAL else if (activity.open) BoxTint.AMBER else BoxTint.GREEN

    /** Lines per kind of fact; the details have the rest. */
    private const val MOST = 4

    fun of(activity: TurnActivity): List<Fact> = files(activity) + checks(activity) +
        cut(activity.alerts.map { Fact(Fact.Kind.ALERT, it) }, Fact(Fact.Kind.ALERT, "need a look")) +
        // Allowed by the user, so counted in one quiet line; which ones is in the details.
        listOfNotNull(activity.warned?.let { Fact(Fact.Kind.WARNED, it) }) +
        cut(
            activity.steps.filter { it.state != ActivityStepState.DONE }.map { Fact(Fact.Kind.OPEN, "Not done: ${it.text}") },
            Fact(Fact.Kind.OPEN, "steps not done"),
        ) + memories(activity)

    /** "7 commands  1:44" */
    fun meta(activity: TurnActivity, now: Long): String = listOfNotNull(
        if (activity.commands > 0u) TurnWords.count(activity.commands.toInt(), "command") else null, TurnWords.elapsed(activity, now),
    ).joinToString("  ")

    private fun files(activity: TurnActivity): List<Fact> {
        val changes = activity.changes
        val all = maxOf(changes.size, activity.files.toInt())
        val shown = if (changes.size > MOST) changes.take(MOST - 1) else changes
        return buildList {
            if (changes.size > 1) {
                // A sum only when every part of it is known.
                val known = changes.size >= activity.files.toInt() && changes.all { it.added != null && it.removed != null }
                add(Fact(Fact.Kind.FILES, "$all files changed", if (known) changes.sumOf { it.added!! } else null, if (known) changes.sumOf { it.removed!! } else null))
            }
            for (change in shown) add(Fact(Fact.Kind.FILE, change.path, change.added, change.removed))
            if (changes.size > shown.size) add(Fact(Fact.Kind.FILE, "and ${all - shown.size} more"))
        }
    }

    /** Failed checks first: they are what the user must not miss. */
    private fun checks(activity: TurnActivity): List<Fact> {
        fun line(check: CheckResult) = when (check.passed) {
            true -> Fact(Fact.Kind.PASSED, "${check.command}: passed")
            false -> Fact(Fact.Kind.FAILED, "${check.command}: failed")
            null -> Fact(Fact.Kind.UNKNOWN, "${check.command}: ran, result not known")
        }
        val (failed, others) = activity.checks.partition { it.passed == false }
        return cut((failed + others).map(::line), Fact(Fact.Kind.UNKNOWN, "checks"))
    }

    private fun memories(activity: TurnActivity) = when (val count = activity.memories.toInt()) {
        0 -> emptyList()
        1 -> listOf(Fact(Fact.Kind.MEMORY, "1 memory changed"))
        else -> listOf(Fact(Fact.Kind.MEMORY, "$count memories changed"))
    }

    private fun cut(lines: List<Fact>, rest: Fact) =
        if (lines.size <= MOST) lines else lines.take(MOST - 1) + rest.copy(text = "${lines.size - MOST + 1} more ${rest.text}")
}
