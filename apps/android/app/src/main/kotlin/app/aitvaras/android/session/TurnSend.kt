package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.SendTiming

/** What Send does while a turn runs (composer.md, "Sending during a turn"). [takesMessages]: the agent takes one without stopping. */
data class TurnSend(val takesMessages: Boolean) {
    val hint get() = if (takesMessages) "Message the agent while it works" else "Queue a message for after this turn"
    val label get() = if (takesMessages) "Send" else "Queue"

    /** The other ways, held behind Send. An agent that can't take one waits for the turn's end anyway. */
    val others: List<Pair<String, SendTiming>>
        get() = listOfNotNull(
            if (takesMessages) "Send after this turn" to SendTiming.AFTER_TURN else null,
            "Stop and send" to SendTiming.STOP_TURN,
        )
}
