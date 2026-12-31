package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.TurnAction

/** How a waiting message goes out before its time (composer.md, "Sending during a turn"). */
enum class WaitingWay(val title: String) {
    InBetween("Send in between"), Interrupt("Interrupt now"), Now("Send now");

    fun action(id: String): TurnAction = if (this == InBetween) TurnAction.SendQueuedIntoTurn(id) else TurnAction.SendQueuedNow(id)
}

/** What a waiting message says. The cases are in design/turns.json, "waiting". */
fun QueuedMessage.note(working: Boolean, archived: Boolean = false): String? = when {
    undelivered -> "Not delivered: the project was deleted"
    waitingOn != null -> if (archived) "Queued until you unarchive this chat" else "Queued, delivers when $waitingOn is online"
    held -> "Editing"
    intoTurn -> "Waiting for the agent's next step"
    working -> "Sends when the turn is done"
    else -> null
}

fun QueuedMessage.ways(working: Boolean): List<WaitingWay> = when {
    waitingOn != null || undelivered || held -> emptyList()
    !working -> listOf(WaitingWay.Now)
    fitsTurn -> listOf(WaitingWay.InBetween, WaitingWay.Interrupt)
    else -> listOf(WaitingWay.Interrupt)
}
