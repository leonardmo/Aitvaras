package app.aitvaras.android

import app.aitvaras.android.session.Choices
import app.aitvaras.android.ui.chat.minutesLeft
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode

class ChoicesTest {
    @Test
    fun onlyWhatWasChosenIsRemembered() {
        assertEquals(listOf("chats.mode" to "ask"), Choices.values(null, null, null, ChatMode.ASK))
        assertEquals(
            listOf("chats.agent" to "codex", "chats.model" to "", "chats.effort" to "high", "chats.mode" to "fullAccess"),
            Choices.values(ChatAgent.CODEX, "", "high", ChatMode.FULL_ACCESS),
        )
        assertEquals(listOf("chats.agent" to "pi", "chats.model" to "server/small:4b"), Choices.values(ChatAgent.PI, "server/small:4b", null, null))
        assertEquals(listOf("chats.agent" to "claude@b2"), Choices.values(ChatAgent.CLAUDE_CODE, null, null, null, "claude@b2"))
    }

    @Test
    fun fullAccessCountsWholeMinutesDown() {
        assertEquals(60, minutesLeft(3_600_000, 0))
        assertEquals(1, minutesLeft(60_000, 59_999))
        assertEquals(2, minutesLeft(120_000, 59_999))
        assertEquals(0, minutesLeft(60_000, 90_000))
    }
}
