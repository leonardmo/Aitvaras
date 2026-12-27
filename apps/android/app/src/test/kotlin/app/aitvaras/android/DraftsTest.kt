package app.aitvaras.android

import androidx.compose.runtime.snapshots.Snapshot
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Drafts
import app.aitvaras.android.session.SavedPick
import app.aitvaras.android.session.words
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_viewmodels.AttachmentKind
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.DraftChoice
import uniffi.aitvaras_viewmodels.DraftDevice
import uniffi.aitvaras_viewmodels.DraftPick
import uniffi.aitvaras_viewmodels.DraftPlace

/** Messages not sent yet, and what the core has of them (chat.md, "Drafts"). */
@RunWith(RobolectricTestRunner::class)
class DraftsTest {
    private val core = SilentCore()
    private val main = CoroutineScope(Dispatchers.Main)
    private val said = mutableListOf<String>()
    private val a = DraftPlace.Chat("a")
    private val b = DraftPlace.Chat("b")
    private val general = DraftPlace.NewChat(null)

    /** Each one is an app that starts with what the core has. */
    private fun drafts() = Drafts(core, SharedFiles(RuntimeEnvironment.getApplication()), main) { said += it.words() }.also { runBlocking { it.load() } }

    private fun run(ms: Long = 0) {
        Snapshot.sendApplyNotifications()
        shadowOf(RuntimeEnvironment.getApplication().mainLooper).idleFor(ms, TimeUnit.MILLISECONDS)
    }

    private fun kept(place: DraftPlace) = core.drafts[place]?.text

    private fun file(id: String) = AttachmentView(id, "$id.txt", AttachmentKind.FILE, "text/plain", 1uL, null, null, null, null, null)

    @After
    fun end() = main.cancel()

    @Test
    fun everyChatAndProjectHasItsOwnAcrossARestart() {
        val before = drafts()
        before[a].text = "First"
        before[b].text = "Second"
        before[general].text = "New"
        before[DraftPlace.NewChat("garden")].text = "Water"
        before[b].attachments.add("plan.txt") { it("plan.txt") }
        before.flush()
        run()
        val after = drafts()
        assertEquals(listOf("First", "Second", "New", "Water"), listOf(a, b, general, DraftPlace.NewChat("garden")).map { after[it].text })
        assertEquals(setOf("a", "b"), after.chats)

        // Emptying the field removes it.
        after[a].text = " "
        after.flush()
        run()
        assertNull(kept(a))
        assertEquals(setOf("b"), after.chats)
    }

    /** A crash comes without a warning, so typing alone has to save. */
    @Test
    fun whatIsTypedIsSavedWithinASecond() {
        val drafts = Drafts(core, SharedFiles(RuntimeEnvironment.getApplication()), main) { throw it }
        runBlocking { drafts.begin() }
        run()
        for (text in listOf("W", "Wa", "Wat")) {
            drafts[a].text = text
            run(400)
        }
        run(600)
        assertEquals("Wat", kept(a))
        drafts[a].text = "Water"
        run(1000)
        assertEquals("Water", kept(a))
    }

    @Test
    fun itsFilesComeBackButNotARefusedOne() {
        val before = drafts()
        before[a].attachments.restore(listOf(file("plan")))
        before[a].attachments.add("big.iso") { throw CoreException.Invalid("Too large") }
        run()
        before.flush()
        run()
        assertEquals(listOf("plan"), drafts()[a].attachments.items.map { it.ready?.id })
        assertEquals(setOf("a"), drafts().chats)
    }

    @Test
    fun aFailedSaveIsSaidOnceAndTriedAgain() {
        val drafts = drafts()
        core.draftsProblem = CoreException.Storage("The disk is full.")
        drafts[a].text = "Wat"
        drafts.flush()
        run()
        drafts[a].text = "Water"
        drafts.flush()
        run()
        assertEquals(listOf("The disk is full."), said)
        core.draftsProblem = null
        // Nothing changed since.
        drafts.flush()
        run()
        assertEquals("Water", kept(a))
    }

    @Test
    fun anOlderTextNeverLandsOnANewerOne() {
        val drafts = drafts()
        val first = CompletableDeferred<Unit>()
        core.draftsWait = first
        drafts[a].text = "Wat"
        drafts.flush()
        run()
        core.draftsWait = null
        drafts[a].text = "Water"
        drafts.flush()
        run()
        assertNull(kept(a))
        first.complete(Unit)
        run()
        assertEquals("Water", kept(a))
    }

    /** The app starts, and what can't be read is said. */
    @Test
    fun unreadableDraftsAreSaid() {
        core.draftsProblem = CoreException.Storage("The drafts can't be read.")
        assertEquals("", drafts()[a].text)
        assertEquals(listOf("The drafts can't be read."), said)
    }

    /** Also a file that is still being added when the chat starts. */
    @Test
    fun whatIsMovedKeepsBothTextsAndItsFiles() {
        val drafts = drafts()
        val slow = CompletableDeferred<AttachmentView>()
        drafts[general].text = "New"
        drafts[general].attachments.add("plan.txt") { slow.await() }
        run()
        drafts[a].text = "Old"
        drafts.move(drafts[general], drafts[a])
        slow.complete(file("plan"))
        run()
        assertEquals("New\nOld", drafts[a].text)
        assertEquals(listOf("plan"), drafts[a].attachments.ready.map { it.id })
        assertTrue(!drafts[general].waits)
        // An empty one adds no line.
        drafts.move(drafts[general], drafts[a])
        assertEquals("New\nOld", drafts[a].text)
    }

    /** The core's form and back. Full access never comes back. */
    @Test
    fun aPickIsTheSameAfterTheCoreKeptIt() {
        val local = SavedPick("garden", "server", true, "PI", null, "lab/small", "", "server", "ASK")
        assertEquals(DraftPick(DraftDevice.Paired("server"), DraftChoice(ChatAgent.PI, null, "lab/small", "", DraftDevice.Paired("server")), ChatMode.ASK), local.forCore())
        for (pick in listOf(local, SavedPick(null, "server", true, "CODEX", "codex:work", "", "high", null, null), SavedPick(null, "server", false, "", null, "", "", null, null)))
            assertEquals(pick, SavedPick.of(pick.place, pick.forCore()))
        assertNull(SavedPick.of(a, local.forCore()))
        assertNull(local.copy(mode = "FULL_ACCESS").forCore().mode)
        assertNull(SavedPick.of(local.place, local.forCore().copy(mode = ChatMode.FULL_ACCESS))!!.mode)
    }
}
