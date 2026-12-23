package app.aitvaras.android

import app.aitvaras.android.session.ChatNews
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary

class ChatNewsTest {
    private fun chat(state: ChatState, unseen: Boolean = false, archived: Boolean = false) = ChatSummary(
        id = "c", projectId = "p", title = "Chat", glyph = "chat", archived = archived, agentTitle = "Claude Code", state = state,
        unseen = unseen, updatedMs = 0uL, mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
    )

    private fun news(before: ChatSummary?, after: ChatSummary?) = ChatNews.between(listOfNotNull(before), listOfNotNull(after))

    @Test
    fun aChatThatStartsToWaitIsNewsOnce() {
        assertEquals(1, news(chat(ChatState.RUNNING), chat(ChatState.NEEDS_YOU)).news.size)
        assertEquals(1, news(null, chat(ChatState.NEEDS_YOU)).news.size)
        assertEquals(ChatNews(emptyList(), emptySet()), news(chat(ChatState.NEEDS_YOU), chat(ChatState.NEEDS_YOU)))
    }

    @Test
    fun anEndIsNewsOnlyWhenNobodySawIt() {
        assertEquals(1, news(chat(ChatState.RUNNING), chat(ChatState.FAILED, unseen = true)).news.size)
        assertEquals(0, news(chat(ChatState.RUNNING), chat(ChatState.FINISHED)).news.size)
        assertEquals(0, news(chat(ChatState.RUNNING), chat(ChatState.NEEDS_YOU, archived = true)).news.size)
    }

    @Test
    fun afterARestartOnlyAChatThatStillWaitsSaysSo() {
        val first = ChatNews.standing(listOf(chat(ChatState.NEEDS_YOU), chat(ChatState.FINISHED, unseen = true), chat(ChatState.NEEDS_YOU, archived = true)))
        assertEquals(listOf(chat(ChatState.NEEDS_YOU)), first.news)
        assertTrue(first.standing && first.settled.isEmpty())
    }

    @Test
    fun anAnswerElsewhereAndADeletedChatTakeTheNotificationBack() {
        assertEquals(setOf("c"), news(chat(ChatState.NEEDS_YOU), chat(ChatState.RUNNING)).settled)
        assertEquals(setOf("c"), news(chat(ChatState.FINISHED, unseen = true), chat(ChatState.SEEN)).settled)
        assertEquals(setOf("c"), news(chat(ChatState.NEEDS_YOU), null).settled)
    }
}
