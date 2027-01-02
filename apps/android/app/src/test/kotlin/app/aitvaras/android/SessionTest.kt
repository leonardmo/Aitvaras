package app.aitvaras.android

import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.HandoverCardView
import uniffi.aitvaras_viewmodels.HandoverView
import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.TranscriptLive

/** What the user typed isn't lost. */
@RunWith(RobolectricTestRunner::class)
class SessionTest {
    @Test
    fun aCancelledMessageComesBackAboveWhatWasTypedSince() {
        assertEquals("Long message", Session.putBack("Long message", ""))
        assertEquals("Long message\nNew one", Session.putBack("Long message", "New one"))
    }

    private fun live(card: HandoverCardView?) = TranscriptLive(
        state = ChatState.RUNNING, queue = listOf(QueuedMessage("a", "First", false, null), QueuedMessage("b", "Second", false, null)),
        stop = null, nextWakeupMs = null,
        handover = HandoverView(ChatAgent.CLAUDE_CODE, ChatAgent.CODEX, 9uL, 80_000uL, 50_000uL, true, everything = true, card = card),
    )

    @Test
    fun theMessageTheCardIsAboutComesBack() {
        assertEquals("Second", Session.waitingMessage(live(HandoverCardView("b", null, false, null)))?.text)
        assertNull(Session.waitingMessage(live(HandoverCardView("gone", null, false, null))))
        assertNull(Session.waitingMessage(live(HandoverCardView(null, null, false, null))))
        assertNull(Session.waitingMessage(live(null)))
    }

    @Test
    fun filesThatStayedOnTheDeviceAreSaid() {
        assertNull(Session.filesStayed(0u, "Server"))
        assertEquals("The message's file stayed on Server. Add it again to send it.", Session.filesStayed(1u, "Server"))
        assertEquals("The message's 2 files stayed on Server. Add them again to send them.", Session.filesStayed(2u, "Server"))
    }

    @Test
    fun aNewRunKeepsAPictureTheCameraJustTook() {
        val context = RuntimeEnvironment.getApplication()
        val fresh = File(context.cacheDir, "camera/new").apply { mkdirs() }
        val old = File(context.cacheDir, "camera/old").apply { mkdirs(); setLastModified(System.currentTimeMillis() - 2 * 60 * 60 * 1000) }
        val copy = File(context.cacheDir, "incoming/copy").apply { mkdirs() }
        SharedFiles(context).clear()
        assertTrue(fresh.exists())
        assertFalse(old.exists())
        assertFalse(copy.exists())
    }
}
