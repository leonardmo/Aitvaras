package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.HandoverCardView
import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.TurnAction

/** How a waiting message goes out before its time (composer.md, "Sending during a turn"). */
enum class WaitingWay(val title: String) {
    InBetween("Send in between"), Interrupt("Interrupt now"), Now("Send now");

    fun action(id: String): TurnAction = if (this == InBetween) TurnAction.SendQueuedIntoTurn(id) else TurnAction.SendQueuedNow(id)
}

/**
 * What a waiting message says. [paused]: the queue doesn't go out by itself, also after a turn
 * that runs. [card]: the handover card that is up; everything waits for its answer. The cases are in design/turns.json, "waiting".
 */
fun QueuedMessage.note(working: Boolean, paused: Boolean = false, card: HandoverCardView? = null, archived: Boolean = false): String? = when {
    undelivered -> "Not delivered: ${undeliveredWhy ?: "the project was deleted"}"
    waitingOn != null -> if (archived) "Queued until you unarchive this chat" else "Queued, delivers when $waitingOn is online"
    held -> "Editing"
    working && card != null -> if (card.summarizing) "Sends when the summary is written" else "Waits for your answer"
    intoTurn -> "Waiting for the agent's next step"
    !working -> null
    paused -> "Paused until you send it"
    else -> "Sends when the turn is done"
}

fun QueuedMessage.ways(working: Boolean, card: HandoverCardView? = null): List<WaitingWay> = when {
    waitingOn != null || undelivered || held -> emptyList()
    !working -> listOf(WaitingWay.Now)
    card != null -> emptyList()
    fitsTurn -> listOf(WaitingWay.InBetween, WaitingWay.Interrupt)
    else -> listOf(WaitingWay.Interrupt)
}
