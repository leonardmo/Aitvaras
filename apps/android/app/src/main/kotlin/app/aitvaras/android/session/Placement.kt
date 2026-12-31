package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.TurnActivity

/**
 * One entry of a chat's list. Every app places the core's rows the same way
 * (activity-panel.md, "Place"); `design/turns.json` has the cases both test.
 */
sealed interface Placed {
    /** The row it is, or the one it is below. */
    val seq: ULong
    val key: Any

    data class Row(val row: TranscriptRow) : Placed {
        override val seq get() = row.seq
        override val key get() = row.seq.toLong()

        /** One quiet line, which stands closer to the next. */
        val isLine
            get() = when (val item = row.item) {
                is TranscriptItem.Tool -> item.memory?.details == null
                is TranscriptItem.Handed, is TranscriptItem.Conversation, is TranscriptItem.Marker, is TranscriptItem.CaughtUp -> true
                is TranscriptItem.Approval, is TranscriptItem.Plan, is TranscriptItem.Questions -> !item.waits
                is TranscriptItem.User, is TranscriptItem.Assistant, is TranscriptItem.Command -> false
            }
    }

    /** A [turn]'s panel or summary. It keeps its key while it moves down with the work. */
    data class Panel(val turn: ULong, override val seq: ULong, val activity: TurnActivity, val detailsOpen: Boolean) : Placed {
        override val key get() = "turn $turn"
    }
}

/** Whether it is a card the user can answer now. */
val TranscriptItem.waits
    get() = when (this) {
        is TranscriptItem.Approval -> actionable && cardId != null
        is TranscriptItem.Plan -> actionable
        is TranscriptItem.Questions -> actionable
        else -> false
    }

/**
 * What of [rows] shows, oldest first: a turn's details only while they are
 * [open], its panel below the work so far. [found] is the row Find looks at,
 * which shows wherever it is.
 */
fun place(rows: List<TranscriptRow>, open: Set<ULong>, found: ULong? = null): List<Placed> {
    val turns = arrayOfNulls<ULong>(rows.size)
    val panels = mutableMapOf<ULong, Placed.Panel>()
    var turn: ULong? = null
    for ((index, row) in rows.withIndex()) {
        val activity = row.activity
        if (activity != null) {
            // A turn that starts above the window has its activity on the first row in it.
            val key = if (activity.first == 0uL) row.seq else activity.first
            val below = if (activity.below == 0uL) row.seq else activity.below
            panels[below] = Placed.Panel(key, below, activity, key in open)
            turn = key
        } else if (row.item is TranscriptItem.User || row.item is TranscriptItem.Handed) {
            turn = null
        }
        turns[index] = turn
    }
    return buildList {
        for ((index, row) in rows.withIndex()) {
            val hidden = if (row.details) turns[index] !in open else row.grouped
            if (!hidden || row.seq == found) add(Placed.Row(row))
            panels[row.seq]?.let(::add)
        }
    }
}

/** "1 of 3": a card's place among those that wait in one chat. Nothing when it's the only one. */
fun cardCount(index: Int, total: Int): String? = if (total > 1) "${index + 1} of $total" else null

/** Whether a proposal still needs the user: servers that are all on only tell so. */
val ProposalView.waits get() = status == "pending" || status == "approved" && (servers.isEmpty() || servers.any { it.status != "enabled" })
