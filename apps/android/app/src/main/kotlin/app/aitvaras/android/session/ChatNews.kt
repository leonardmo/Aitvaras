package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary

/** What a change of a device's chat list means for notifications. */
data class ChatNews(
    /** Chats that now wait for the user, or ended while nobody looked. */
    val news: List<ChatSummary>,
    /** Chats whose earlier notification no longer says anything. */
    val settled: Set<String>,
    /** From the first list since the app started: how things stand, not a change. */
    val standing: Boolean = false,
) {
    companion object {
        private val ENDED = setOf(ChatState.FINISHED, ChatState.FAILED, ChatState.STOPPED)

        /**
         * What the first list says. Android may have started the app by itself, as after a restart of
         * the phone, which takes every notification along: a chat that waits still has to say so.
         */
        fun standing(chats: List<ChatSummary>) = ChatNews(chats.filter { it.state == ChatState.NEEDS_YOU && !it.archived }, emptySet(), standing = true)

        fun between(before: List<ChatSummary>, after: List<ChatSummary>): ChatNews {
            val earlier = before.associateBy { it.id }
            val news = after.filter { chat ->
                chat.state != earlier[chat.id]?.state && !chat.archived &&
                    (chat.state == ChatState.NEEDS_YOU || (chat.state in ENDED && chat.unseen))
            }
            val told = news.map { it.id }.toSet()
            val still = after.filter { it.state == ChatState.NEEDS_YOU || (it.state in ENDED && it.unseen) }.map { it.id }.toSet()
            return ChatNews(news, earlier.keys - told - still)
        }
    }
}
