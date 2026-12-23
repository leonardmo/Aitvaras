package app.aitvaras.android

import app.aitvaras.android.ui.chat.HandoverWords
import app.aitvaras.android.ui.chat.ToolMarks
import app.aitvaras.android.ui.chat.WorkerWords
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.HandoverView
import uniffi.aitvaras_viewmodels.ToolMarkKind
import uniffi.aitvaras_viewmodels.WorkerChoice

class DecisionWordsTest {
    private fun choice(device: String, name: String = "Server", online: Boolean = true) =
        WorkerChoice(device, name, ChatAgent.CODEX, "model", "high", worktrees = true, online = online)

    @Test
    fun devicesWithTheSameNameCanBeToldApart() {
        val all = listOf(choice("abcdefg1"), choice("abcdefg2"), choice("x", "Mac", online = false))
        assertEquals(
            listOf("Codex model High on Server (abcdefg1)", "Codex model High on Server (abcdefg2)", "Codex model High on Mac (offline)"),
            all.map { WorkerWords.choice(it, all) },
        )
    }

    @Test
    fun aToolIsNeverMarkedLooserThanItSays() {
        assertEquals(listOf(ToolMarkKind.CRITICAL), ToolMarks.allowed(ToolMarkKind.CRITICAL))
        assertEquals(false, ToolMarkKind.READ in ToolMarks.allowed(ToolMarkKind.CHANGE))
    }

    @Test
    fun theCatchUpIsPutInWords() {
        fun handover(messages: ULong, tokens: ULong, over: Boolean) =
            HandoverView(ChatAgent.CLAUDE_CODE, ChatAgent.CODEX, messages, tokens, 50_000uL, over, everything = true, card = null)
        assertEquals("Codex catches up on 1 message (about 900 tokens) with your next message", HandoverWords.line(handover(1uL, 900uL, false)))
        assertEquals(
            "Codex hasn't seen 212 messages (about 80k tokens), more than the 50k it takes at once.",
            HandoverWords.title(handover(212uL, 79_600uL, true)),
        )
    }
}
