package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode

/** What a project's next new chat starts with, as the core's settings name it (chat.md, "New chats"). */
object Choices {
    /** Only what was chosen, with the agent's [account] unless that is its first one; an empty model or effort is the agent's default. */
    fun values(agent: ChatAgent?, model: String?, effort: String?, mode: ChatMode?, account: String? = null): List<Pair<String, String>> = listOfNotNull(
        agent?.let { "chats.agent" to (account ?: it.id) },
        model?.let { "chats.model" to it },
        effort?.let { "chats.effort" to it },
        mode?.let {
            "chats.mode" to when (it) {
                ChatMode.ASK -> "ask"
                ChatMode.AUTO -> "auto"
                ChatMode.FULL_ACCESS -> "fullAccess"
            }
        },
    )
}
