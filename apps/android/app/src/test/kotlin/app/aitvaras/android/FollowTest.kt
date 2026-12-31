package app.aitvaras.android

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.test.swipeUp
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.PanelMemory
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.DockRoom
import app.aitvaras.android.ui.chat.RowActions
import app.aitvaras.android.ui.chat.Rows
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.MarkerTone
import uniffi.aitvaras_viewmodels.MemoryRow
import uniffi.aitvaras_viewmodels.MemoryUndoView
import uniffi.aitvaras_viewmodels.QuestionAnswer
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.WindowRequest

/** chat.md, "Long chats stay fast": the end is followed, and everything before it can be reached. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class FollowTest {
    @get:Rule val compose = createComposeRule()

    internal object None : RowActions {
        override val panels = PanelMemory()
        override fun approve(card: String, forProject: Boolean) {}
        override fun deny(card: String) {}
        override fun answerPlan(request: String, approve: Boolean) {}
        override fun answerQuestions(request: String, answers: List<QuestionAnswer>) {}
        override fun cancelMessage(id: String) {}
        override fun undoMemory(change: MemoryUndoView) {}
        override fun openMemory() {}
        override val openChat: (String) -> Unit = {}
        override fun forgetMemory(memory: MemoryRow) {}
        override fun editMemory(memory: MemoryRow) {}
        override val allowProposalAgain: ((String, UInt) -> Unit)? = null
        override val stopAndContinue: (() -> Unit)? = null
        override fun openFile(seq: ULong, file: AttachmentView) {}
        override val filesStayOn: String? = null
    }

    /** Answers with the rows a window has, as the core does. */
    private class Core(var total: Int, val visible: (Int) -> Boolean = { true }) {
        val asked = mutableListOf<WindowRequest>()
        var window: WindowRequest = Transcript.tail
        val transcript = Transcript { asked += it; window = it; send() }
        fun range(): IntRange = when (val w = window) {
            is WindowRequest.Tail -> maxOf(1, total - w.rows.toInt() + 1)..total
            is WindowRequest.Around -> maxOf(1, w.seq.toInt() - w.before.toInt())..minOf(total, w.seq.toInt() + w.after.toInt())
        }
        fun send() {
            val r = range()
            transcript.apply(listOf(TranscriptPatch.Reset(
                r.map { TranscriptRow(it.toULong(), TranscriptItem.Marker("row $it", MarkerTone.INFO), grouped = !visible(it)) },
                total.toULong(), (total - r.last).toULong(),
                TranscriptLive(state = ChatState.RUNNING, queue = emptyList(), stop = null, nextWakeupMs = null), null)))
        }
    }

    private fun show(core: Core) {
        core.send()
        compose.setContent { AitvarasTheme(dark = false) { Box(Modifier.fillMaxSize()) { Rows(core.transcript, null, { CardInputs() }, None) } } }
        compose.waitForIdle()
    }
    private fun shown(text: String) = compose.onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty()

    @Test fun theEndIsFollowedWithoutAskingForMore() {
        val core = Core(250); show(core)
        repeat(300) { core.total++; compose.runOnIdle { core.send() } }
        compose.waitForIdle()
        assertTrue(shown("row 550"))
        assertEquals(emptyList<WindowRequest>(), core.asked)
    }

    @Test fun backAtTheEndItFollowsAgain() {
        val core = Core(250); show(core)
        var n = 0
        while (core.asked.isEmpty() && n++ < 60) { compose.onRoot().performTouchInput { swipeDown() }; compose.waitForIdle() }
        n = 0
        while (!shown("row 250") && n++ < 80) { compose.onRoot().performTouchInput { swipeUp() }; compose.waitForIdle() }
        repeat(2) { compose.onRoot().performTouchInput { swipeUp() }; compose.waitForIdle() }
        repeat(300) { core.total++; compose.runOnIdle { core.send() } }
        compose.waitForIdle()
        assertTrue("newest row shown", shown("row 550"))
    }

    @Test fun olderRowsBehindALongFoldedTurnCanBeReached() {
        // user 1, answer 2, user 3, 300 folded calls, answer 304
        val core = Core(304) { it in setOf(1, 2, 3, 304) }; show(core)
        repeat(6) { compose.onRoot().performTouchInput { swipeDown() }; compose.waitForIdle() }
        assertTrue("the prompt can be reached", shown("row 3"))
        assertEquals("no more than it takes", listOf<WindowRequest>(WindowRequest.Tail(400u)), core.asked)
    }

    @Test fun aTurnLongerThanTheCoreSendsEndsTheSearch() {
        val core = Core(5_000) { it == 5_000 }; show(core)
        assertEquals(WindowRequest.Tail(2_000u), core.asked.last())
        assertTrue(shown("row 5000"))
    }

    @Test fun aMatchTheUserJumpedToStays() {
        val core = Core(1_000)
        core.send()
        core.transcript.around(300uL)
        compose.setContent { AitvarasTheme(dark = false) { Box(Modifier.fillMaxSize()) { Rows(core.transcript, OpenChat.Jump(300uL), { CardInputs() }, None) } } }
        compose.waitForIdle()
        assertTrue(shown("row 300"))
        assertTrue(core.asked.none { it is WindowRequest.Tail })
    }

    @Test fun aChatThatTakesAnothersPlaceStaysWhereTheUserScrolled() {
        val copy = Core(150)
        val live = Core(150)
        copy.send()
        live.send()
        var shownChat by mutableStateOf(copy)
        compose.setContent { AitvarasTheme(dark = false) { Box(Modifier.fillMaxSize()) { Rows(shownChat.transcript, null, { CardInputs() }, None) } } }
        compose.waitForIdle()
        // Its device is back: the same chat, from there.
        compose.runOnIdle { shownChat = live }
        compose.waitForIdle()
        repeat(2) { compose.onRoot().performTouchInput { swipeDown() }; compose.waitForIdle() }
        compose.runOnIdle { live.total++; live.send() }
        compose.waitForIdle()
        assertFalse("pulled back to the end", shown("row 151"))
        assertTrue(shown("Jump to latest"))
    }

    /** A card's height is known after the chat is laid out, and the dock's changes with the draft. */
    @Test fun aChatWithAWaitingCardOpensAtItsEnd() {
        val core = Core(150)
        core.send()
        var room by mutableIntStateOf(0)
        compose.setContent {
            AitvarasTheme(dark = false) {
                val taken = { room }
                Box(Modifier.fillMaxSize()) { Rows(core.transcript, null, { CardInputs() }, None, taken, DockRoom(taken, LocalDensity.current, 0.dp)) }
            }
        }
        compose.waitForIdle()
        for (high in listOf(200, 700, 640)) {
            compose.runOnIdle { room = high }
            compose.waitForIdle()
            val screen = compose.onRoot().fetchSemanticsNode().boundsInRoot.bottom
            val last = compose.onNodeWithText("row 150").fetchSemanticsNode().boundsInRoot.bottom
            assertTrue("the end is right above the card: $last of $screen, $high taken", last <= screen - high && last > screen - high - 160)
            assertFalse(shown("Jump to latest"))
        }
    }
}
