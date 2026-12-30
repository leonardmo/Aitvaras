package app.aitvaras.android

import app.aitvaras.android.session.Explained
import app.aitvaras.android.session.Explainers
import app.aitvaras.android.session.Explaining
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.android.ui.chat.head
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.aitvaras_viewmodels.ChatAgent

/** What a small model says a command does (D30). */
@RunWith(RobolectricTestRunner::class)
class ExplainingTest {
    private fun TestScope.launcher(): (suspend () -> Unit) -> Unit = { work -> backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { work() } }

    @Test
    fun itAsksOnceAndAgainOnlyAfterAFailure() = runTest {
        val explaining = Explaining()
        val answer = CompletableDeferred<String?>()
        var asked = 0
        explaining.start(launcher()) { asked++; answer.await() }
        explaining.start(launcher()) { asked++; "another" }
        assertEquals(Explained.Running, explaining.state)
        answer.completeExceptionally(IllegalStateException("private words"))
        val failed = explaining.state as Explained.Failed
        assertFalse("private words" in failed.why)
        explaining.start(launcher()) { asked++; "Lists the files." }
        assertEquals(Explained.Done("Lists the files."), explaining.state)
        explaining.start(launcher()) { asked++; "again" }
        assertEquals(2, asked)
    }

    @Test
    fun noAnswerMeansItIsOff() = runTest {
        val explaining = Explaining()
        explaining.start(launcher()) { null }
        assertEquals(Explained.Off, explaining.state)
    }

    @Test
    fun hiddenCharactersInItAreSpelledOut() {
        val request = RequestContent.of("Bash", "", """{"command":"ls"}""", emptyList())
        assertEquals("Lists⟨U+202E⟩ files.", request.head(Explained.Done("Lists\u202E files.")).headline)
    }

    @Test
    fun onlyCommandsAreExplained() {
        assertTrue(RequestContent.runsCommand("Bash"))
        assertTrue(RequestContent.runsCommand("mcp__aitvaras__run_outside_sandbox"))
        assertFalse(RequestContent.runsCommand("Read"))
        val other = RequestContent.of("Write", "", """{"file_path":"a","content":"ls"}""", emptyList())
        assertEquals(other.title, other.head(Explained.Running).headline)
    }

    @Test
    fun theMenuHoldsOffOnAndTheModels() {
        val models = listOf("tiny-1" to "Tiny")
        assertEquals(listOf("Off", "Small model", "Tiny"), Explainers.options(ChatAgent.CLAUDE_CODE, "default", models).map { it.second })
        assertEquals(listOf("Off", "The chat's own model"), Explainers.options(ChatAgent.PI, "off", emptyList()).map { it.second })
        // Picked on another device, whose list this one doesn't have.
        assertEquals("other-2", Explainers.options(ChatAgent.CODEX, "other-2", models).last().first)
        assertNull(Explainers.agent("chats.mode"))
        assertEquals(ChatAgent.PI, Explainers.agent("chats.explain.pi"))
    }
}
