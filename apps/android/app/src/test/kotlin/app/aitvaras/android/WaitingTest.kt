package app.aitvaras.android

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.performTextInput
import app.aitvaras.android.ui.LocalUserIsHere
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.rememberField
import app.aitvaras.android.ui.chat.QuestionBody
import app.aitvaras.android.ui.chat.SecretField
import app.aitvaras.android.session.CardInputs
import uniffi.aitvaras_viewmodels.QuestionView
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import android.os.Looper
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.waitingSource
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.chat.WaitingOver
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import android.app.NotificationManager
import androidx.compose.foundation.clickable
import androidx.compose.material3.Text
import androidx.compose.ui.test.click
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.Sheet
import uniffi.aitvaras_ffi.CardDeskInterface
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.ProposalServerView
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.SubchatRow
import uniffi.aitvaras_viewmodels.SubchatsPatch
import uniffi.aitvaras_viewmodels.ToolMarkKind
import uniffi.aitvaras_viewmodels.ToolMarkView
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.WaitingCard
import uniffi.aitvaras_viewmodels.WaitingPlace
import uniffi.aitvaras_viewmodels.WaitingShown
import uniffi.aitvaras_viewmodels.WaitingView

/**
 * Cards of other chats over the open one, and notifications that wait (#700). What counts as an answer is the core's
 * (`tests/waiting_desk.rs`); here: the app shows exactly what the core says, and asks it before every answer.
 */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class WaitingTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    /** Shows what the test says and takes the answers it allows. */
    private class Desk : CardDeskInterface {
        var view = WaitingView(null, 0u, null)
        var takes = true
        var places = emptyList<WaitingPlace>()
        var devices = 0u
        val heard = mutableListOf<String>()
        override fun update(places: List<WaitingPlace>, openChat: String?, devices: UInt) = view.also {
            this.places = places
            this.devices = devices
            heard += "update $openChat"
        }
        override fun view() = view
        override fun open() = view.also { heard += "open" }
        override fun putAway() = WaitingView(view.bar, view.number, null).also {
            view = it
            heard += "close"
        }
        override fun next() = view.also { heard += "next" }
        override fun answer(turn: ULong) = takes.also { heard += "answer $turn" }
    }

    private val phone = SilentCore()
    private val desk = Desk()
    private val context = RuntimeEnvironment.getApplication()

    private fun chat(id: String, state: ChatState = ChatState.NEEDS_YOU) = ChatSummary(
        id, "p", "Chat $id", "bug", false, "Codex", ChatAgent.CODEX, null, state, false, 1uL, ChatMode.ASK, true, null, null, emptyList(), null, parent = null, model = "m", effort = "high",
    )

    private fun asks(card: String) = TranscriptRow(1u, TranscriptItem.Approval("r", card, "Bash", "", """{"command":"ls"}""", emptyList(), false, null, false, true, null, null))

    private fun shown(card: String, turn: ULong, armed: Boolean = true, device: String = "mac") =
        WaitingView("1 chat needs you", 1u, WaitingShown(turn, device, "Laptop", chat("b"), WaitingCard.Row(asks(card)), "1 of 3", armed, null))

    private fun devices(vararg links: Pair<String, DeviceLink>) =
        phone.devices.onPatches(listOf(DevicesPatch.Reset(links.map { (id, link) -> DeviceRow(id, id, true, link, null, false, null, true) })))

    private fun session(): Session {
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES", "android.permission.POST_NOTIFICATIONS")
        for (id in listOf("mac", "server")) phone.remotes[id] = SilentRemote()
        val session = Session(phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { desk })
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        devices("mac" to DeviceLink.ONLINE, "server" to DeviceLink.ONLINE)
        for (remote in phone.remotes.values) remote.chats!!.onPatches(listOf(ChatsPatch.Reset(emptyList())))
        return session
    }

    private fun waits(device: String, vararg chats: String) =
        phone.remotes[device]!!.waiting!!.onPatches(listOf(SubchatsPatch.Reset(chats.map { SubchatRow(chat(it), "", 0u, null, listOf(asks("card $it")), emptyList(), emptyList()) })))

    private fun show(session: Session) = compose.setContent {
        CompositionLocalProvider(LocalDock provides DockState()) { Box(Modifier.fillMaxSize()) { WaitingOver(session) { 0 } } }
    }

    @Test
    fun theCoreHearsOfEveryWaitingChatAndWhetherItsDeviceCanBeReached() {
        val session = session()
        waits("mac", "a")
        waits("server", "b", "c")
        assertEquals(listOf("mac" to listOf("a"), "server" to listOf("b", "c")), session.waitingSource.places.map { place -> place.device to place.chats.map { it.chat.id } })
        assertNull(session.waitingSource.open)
        devices("mac" to DeviceLink.ONLINE, "server" to DeviceLink.OFFLINE)
        assertEquals(listOf(true, false), session.waitingSource.places.map { it.canAnswer })
        // Removed: nothing of it stays.
        devices("mac" to DeviceLink.ONLINE)
        assertEquals(listOf<String?>("mac"), session.waitingSource.places.map { it.device })
        session.open(session.devices.first(), "a")
        assertEquals("a", session.waitingSource.open)
    }

    @Test
    fun theNumberFollowsWithoutAScreenAndGoesAtZero() {
        val posted = shadowOf(context.getSystemService(NotificationManager::class.java))
        fun number() = posted.allNotifications.filter { it.channelId == "number" }.map { it.number }
        desk.view = WaitingView(null, 2u, null)
        session()
        assertEquals(emptyList<Int>(), number())
        waits("mac", "a", "b")
        settle()
        assertEquals(listOf(2), number())
        // Answered on the Mac.
        desk.view = WaitingView(null, 0u, null)
        waits("mac")
        settle()
        assertEquals(emptyList<Int>(), number())
    }

    /** What waits, and then the number of it: one change after the other. */
    private fun settle() = repeat(2) {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    fun theBarOpensTheCardWithItsChatAndDevice() {
        val session = session()
        waits("mac", "b")
        desk.view = WaitingView("1 chat needs you", 1u, null)
        show(session)
        compose.onNodeWithText("1 chat needs you").performClick()
        assertTrue("open" in desk.heard)
        desk.view = shown("c", 1uL)
        compose.runOnIdle { session.waiting.look() }
        for (text in listOf("Chat b", "on Laptop", "1 of 3")) compose.onNodeWithText(text).assertExists()
        // The bar is gone while the card shows.
        compose.onNodeWithText("1 chat needs you").assertDoesNotExist()
        compose.onNodeWithText("Skip").performClick()
        compose.onNodeWithContentDescription("Close").performClick()
        assertEquals(listOf("next", "close"), desk.heard.takeLast(2))
        compose.onNodeWithText("Chat b").assertDoesNotExist()
    }

    @Test
    fun anAnswerGoesToTheCardsOwnDeviceOnceTheCoreTakesIt() {
        val session = session()
        waits("mac", "b")
        desk.view = shown("c", 7uL)
        show(session)
        compose.onNodeWithText("Deny").assertIsEnabled().performClick()
        assertTrue("answer 7" in desk.heard)
        assertEquals(listOf("c"), phone.remotes["mac"]!!.denied)
        assertTrue(phone.remotes["server"]!!.denied.isEmpty())
    }

    /** The second half of a double tap on Allow finds no button of the chat behind. */
    @Test
    fun theChatBehindTakesNoTapRightAfterACard() {
        val session = session()
        waits("mac", "b")
        desk.view = shown("c", 1uL)
        var tapped = 0
        compose.setContent {
            CompositionLocalProvider(LocalDock provides DockState()) {
                Box(Modifier.fillMaxSize()) {
                    Box(Modifier.fillMaxSize().clickable { tapped++ }) { Text("Behind") }
                    WaitingOver(session) { 0 }
                }
            }
        }
        compose.onNodeWithText("Deny").assertExists()
        compose.mainClock.autoAdvance = false
        desk.view = WaitingView(null, 0u, null)
        compose.runOnUiThread {
            session.waiting.look()
            Snapshot.sendApplyNotifications()
        }
        repeat(3) {
            compose.mainClock.advanceTimeByFrame()
            shadowOf(Looper.getMainLooper()).idle()
        }
        compose.onNodeWithText("Deny").assertDoesNotExist()
        compose.onRoot().performTouchInput { click(center) }
        compose.mainClock.advanceTimeBy(300)
        assertEquals(0, tapped)
        compose.mainClock.advanceTimeBy(800)
        compose.onRoot().performTouchInput { click(center) }
        compose.mainClock.advanceTimeBy(300)
        assertEquals(1, tapped)
    }

    /** It appeared or changed under the finger, or a second tap came after the answer. */
    @Test
    fun aTapTheCoreRefusesAnswersNothing() {
        val session = session()
        waits("mac", "b")
        desk.view = shown("c", 1uL, armed = false)
        show(session)
        compose.onNodeWithText("Deny").assertIsNotEnabled()
        // It looks ready, but the card changed since it was drawn.
        desk.view = shown("c", 2uL)
        desk.takes = false
        compose.runOnIdle { session.waiting.look() }
        compose.onNodeWithText("Deny").performClick()
        assertTrue("answer 2" in desk.heard)
        assertTrue(phone.remotes["mac"]!!.denied.isEmpty())
    }

    /** Another server of the proposal got ready: what the user chose for the first one stays. */
    @Test
    fun whatWasEnteredStaysWhileTheCardChanges() {
        val session = session()
        waits("mac", "b")
        fun server(id: String, status: String) =
            ProposalServerView(id, id, status, listOf(ToolMarkView("write", ToolMarkKind.CHANGE)), false, false, emptyList(), emptyList(), false, null)
        fun proposal(turn: ULong, second: String) = WaitingView(
            "1 chat needs you", 1u,
            WaitingShown(
                turn, "mac", "Laptop", chat("b"),
                WaitingCard.Proposal(ProposalView("p", 1u, "approved", false, emptyList(), emptyList(), listOf(server("one", "ready"), server("two", second)))), null, true, null,
            ),
        )
        desk.view = proposal(1uL, "checking")
        show(session)
        compose.onNodeWithText("write").performClick()
        compose.onNodeWithText("Critical").performClick()
        compose.onNodeWithText("Critical").assertExists()
        desk.view = proposal(2uL, "failed")
        compose.runOnIdle { session.waiting.look() }
        compose.onNodeWithText("Try Again").assertExists()
        compose.onNodeWithText("Critical").assertExists()
        // Closed and opened again: the tool must not fall back to the looser mark.
        val open = desk.view
        compose.runOnIdle { session.waiting.close() }
        compose.onNodeWithText("Try Again").assertDoesNotExist()
        desk.view = open
        compose.runOnIdle { session.waiting.look() }
        compose.onNodeWithText("Critical").assertExists()
    }

    /** Sheets and dialogs are windows of their own, which the activity hears nothing of. */
    @Test
    fun aTouchInASheetOrADialogCountsAsBeingHere() {
        var here = 0
        val asks = mutableStateOf(false)
        compose.setContent {
            CompositionLocalProvider(LocalUserIsHere provides { here++ }) {
                if (asks.value) Ask("Sure?", {}, confirm = {}) { Text("In the dialog") } else Sheet("Menu", {}) { Text("In the sheet") }
            }
        }
        for ((text, dialog) in listOf("In the sheet" to false, "In the dialog" to true)) {
            compose.runOnIdle {
                asks.value = dialog
                here = 0
            }
            compose.onNodeWithText(text).performTouchInput { click() }
            compose.runOnIdle { assertTrue(text, here > 0) }
        }
    }

    @Test
    fun backPutsTheCardAwayAndAnswersNothing() {
        val session = session()
        waits("mac", "b")
        desk.view = shown("c", 1uL)
        show(session)
        compose.onNodeWithText("Chat b").assertExists()
        compose.runOnUiThread { compose.activity.onBackPressedDispatcher.onBackPressed() }
        compose.onNodeWithText("Chat b").assertDoesNotExist()
        assertTrue(desk.heard.none { it.startsWith("answer") })
    }

    @Test
    fun theCardOfARemovedDeviceIsGone() {
        val session = session()
        waits("mac", "b")
        desk.view = shown("c", 1uL)
        show(session)
        compose.onNodeWithText("Chat b").assertExists()
        // Even if the core hadn't heard of it yet.
        compose.runOnIdle { devices("server" to DeviceLink.ONLINE) }
        compose.onNodeWithText("Chat b").assertDoesNotExist()
    }

    // Notifications.

    private val notifications get() = shadowOf(context.getSystemService(NotificationManager::class.java)).allNotifications

    @Test
    fun aChatsNotificationWaitsForTheDeviceTheUserIsOn() {
        session()
        phone.time = CompletableDeferred()
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a", ChatState.RUNNING)))))
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a")))))
        assertEquals("mac", phone.asked.last())
        assertTrue(notifications.isEmpty())
        phone.time.complete(true)
        assertEquals(1, notifications.size)
        // Answered elsewhere.
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a", ChatState.RUNNING)))))
        assertTrue(notifications.isEmpty())
    }

    @Test
    fun answeredElsewhereWhileItWaitedItNeverShows() {
        session()
        phone.time = CompletableDeferred()
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a")))))
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a", ChatState.RUNNING)))))
        phone.time.complete(true)
        assertTrue(notifications.isEmpty())
    }

    /** The keyboard is another window, so each field says it: a long answer in a card counts like one in the composer. */
    @Test
    fun typingInAnyFieldCountsAsBeingHere() {
        var here = 0
        compose.setContent {
            CompositionLocalProvider(LocalUserIsHere provides { here++ }) {
                Column {
                    QuestionBody(QuestionView("q", "Which?", emptyList(), false, true), false, remember { CardInputs() })
                    var key by remember { mutableStateOf("") }
                    SecretField("Key", key) { key = it }
                    var name by rememberField("")
                    WellField(name, "Name") { name = it }
                }
            }
        }
        for ((done, field) in listOf("Your own answer", "Key", "Name").withIndex()) {
            compose.onNodeWithContentDescription(field).performTextInput("a")
            compose.runOnIdle { assertEquals(done + 1, here) }
        }
    }

    @Test
    fun theCoreHearsOfTheUserEveryFewSecondsAndWhenTheyLeave() {
        val session = session()
        session.userIsHere(10_000)
        session.userIsHere(11_000)
        session.userIsHere(15_000)
        session.userLeft()
        session.userIsHere(15_500)
        assertEquals(listOf("here", "here", "left", "here"), phone.presence)
    }
}
