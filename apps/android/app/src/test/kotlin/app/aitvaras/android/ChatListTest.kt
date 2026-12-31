package app.aitvaras.android

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertContentDescriptionContains
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.DockFace
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.chat.InsteadOfComposer
import app.aitvaras.android.ui.chat.LoadingChat
import app.aitvaras.android.ui.chats.ChatMenu
import app.aitvaras.android.ui.chats.ChatOnDevice
import app.aitvaras.android.ui.chats.ChatRow
import app.aitvaras.android.ui.chats.ChatsScreen
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatSignal
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStatus
import uniffi.aitvaras_viewmodels.ProjectStatusKind
import uniffi.aitvaras_viewmodels.ProjectsPatch

/** The chat list, a chat's menu, and the project being created (android.md, "Chats" and "Projects"). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1600dp-xhdpi")
class ChatListTest {
    @get:Rule
    val compose = createComposeRule()

    private val phone = SilentCore()

    private fun chat(id: String, state: ChatState = ChatState.SEEN) = ChatSummary(
        id = id, projectId = "p", title = "Chat $id", glyph = "chat", archived = false, agentTitle = "Codex", state = state, unseen = false, updatedMs = 1uL,
        mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
    )

    private fun devices(vararg links: Pair<String, DeviceLink>) =
        phone.devices.onPatches(listOf(DevicesPatch.Reset(links.map { (id, link) -> DeviceRow(id, id, true, link, null, false, null, true) })))

    private fun session(vararg chats: ChatSummary, status: (List<ChatSignal>) -> ProjectStatus? = { null }): Session {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES")
        for (id in listOf("mac", "server")) phone.remotes[id] = SilentRemote()
        val session = Session(
            phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, projectStatus = status, cardDesk = { NoCards },
        )
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        devices("mac" to DeviceLink.ONLINE, "server" to DeviceLink.ONLINE)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(ProjectRow("p", "Garden", false, null, null, null, null, null)))))
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(chats.toList())))
        phone.remotes["server"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(emptyList())))
        return session
    }

    private fun list(session: Session) = compose.setContent {
        AitvarasTheme(dark = false) { CompositionLocalProvider(LocalDock provides DockState()) { ChatsScreen(session) } }
    }

    /** #555: the core's words at the icon, only while the box is closed. */
    @Test
    fun aClosedProjectSaysWhatIsMostUrgent() {
        list(session(chat("a", ChatState.FAILED)) { ProjectStatus(ProjectStatusKind.FAILED, "1 chat failed") })
        compose.onAllNodes(hasContentDescription("1 chat failed")).assertCountEquals(0)
        compose.onNodeWithText("Garden").performClick()
        compose.onNodeWithText("Garden").assertContentDescriptionContains("1 chat failed")
        compose.onNodeWithText("Chat a").assertDoesNotExist()
    }

    @Test
    fun archivedChatsAreFoldedAtTheEndOfTheirProject() {
        list(session(chat("a"), chat("b").copy(archived = true)))
        compose.onNodeWithText("Chat a").assertExists()
        compose.onNodeWithText("Chat b").assertDoesNotExist()
        compose.onNodeWithText("Archived (1)").performClick()
        compose.onNodeWithText("Chat b").assertExists()
        compose.onNodeWithText("Archived (1)").performClick()
        compose.onNodeWithText("Chat b").assertDoesNotExist()
    }

    /** #558 */
    @Test
    fun aRowMarksFullAccessAndACopyDoesNot() {
        val chat = chat("a").copy(mode = ChatMode.FULL_ACCESS, fullAccessOpen = true, keepAwake = true)
        compose.setContent {
            AitvarasTheme(dark = false) {
                Column {
                    ChatRow(ChatOnDevice("mac", "Mac", chat)) {}
                    ChatRow(ChatOnDevice("mac", "Mac", chat, copy = true)) {}
                    ChatRow(ChatOnDevice("mac", "Mac", chat("b")), matches = 3) {}
                }
            }
        }
        compose.onAllNodes(hasContentDescription("Full access, no time limit")).assertCountEquals(1)
        compose.onAllNodes(hasContentDescription("Keeps Mac awake until the chat continues")).assertCountEquals(1)
        compose.onNodeWithText("Chat b").assertContentDescriptionContains("3 matching messages")
    }

    @Test
    fun theMenuGreysWhatTheChatCantDoNow() {
        val session = session(chat("a", ChatState.RUNNING))
        compose.setContent { AitvarasTheme(dark = false) { ChatMenu(session, session.devices.first(), session.devices.first().chat("a")!!) {} } }
        for (off in listOf("Archive", "Delete…")) compose.onNodeWithText(off).assertIsNotEnabled()
        compose.onAllNodes(hasText("Once this turn has ended")).assertCountEquals(2)
        for (on in listOf("Rename", "Choose glyph", "Move to…", "New subchat")) compose.onNodeWithText(on).assertIsEnabled()
        // Its device goes away while the menu is open.
        compose.runOnIdle { devices("mac" to DeviceLink.OFFLINE, "server" to DeviceLink.ONLINE) }
        for (off in listOf("Rename", "Choose glyph", "Move to…", "New subchat", "Archive", "Delete…")) compose.onNodeWithText(off).assertIsNotEnabled()
        compose.onNodeWithText("mac is offline").assertExists()
        compose.onNodeWithText("Once this turn has ended").assertDoesNotExist()
    }

    @Test
    fun anArchivedChatHasNoMove() {
        val session = session(chat("a").copy(archived = true))
        compose.setContent { AitvarasTheme(dark = false) { ChatMenu(session, session.devices.first(), session.devices.first().chat("a")!!) {} } }
        compose.onNodeWithText("Move to…").assertDoesNotExist()
        compose.onNodeWithText("Unarchive").assertIsEnabled()
    }

    @Test
    fun aMovingChatTakesNoMessages() {
        val session = session(chat("a", ChatState.MOVING))
        session.open(session.devices.first(), "a")
        val open = session.chat!!
        assertEquals(DockFace.Instead(open), DockFace.of(session))
        compose.setContent { AitvarasTheme(dark = false) { InsteadOfComposer(session, open) } }
        compose.onNodeWithText("Moving to another device…").assertExists()
        compose.onNodeWithText("Unarchive").assertDoesNotExist()
        // The move failed: the composer is back.
        compose.runOnIdle { phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a"))))) }
        assertEquals(DockFace.Write(open), DockFace.of(session))
    }

    @Test
    fun aSlowChatSaysThatItLoads() {
        var reached by mutableStateOf(true)
        compose.mainClock.autoAdvance = false
        compose.setContent { AitvarasTheme(dark = false) { Box(Modifier) { LoadingChat("Mac", reached) } } }
        compose.mainClock.advanceTimeBy(300)
        compose.onNodeWithText("Getting the chat from Mac…").assertDoesNotExist()
        compose.mainClock.advanceTimeBy(400)
        compose.onNodeWithText("Getting the chat from Mac…").assertExists()
        reached = false
        compose.mainClock.advanceTimeBy(100)
        compose.onNodeWithText("Mac can't be reached now. The chat comes when it's back.").assertExists()
    }

    @Test
    fun aNewProjectKeepsWhatWasTyped() {
        val session = session()
        val actions = session.projectActions
        actions.startNew()
        val draft = actions.draft!!
        draft.name = "Greenhouse"
        draft.setFolder("server", "/srv/greenhouse", true)
        actions.closeNew()
        assertNull(actions.draft)
        // Unpaired meanwhile: its folder would be asked for on a device that isn't there.
        devices("mac" to DeviceLink.ONLINE)
        actions.startNew()
        assertSame(draft, actions.draft)
        assertEquals("Greenhouse" to setOf("mac"), draft.name to draft.folders.keys)
        // With no folder left it starts on the first device again.
        draft.leaveOut("mac")
        actions.closeNew()
        actions.startNew()
        assertEquals(setOf("mac"), draft.folders.keys)
    }

    @Test
    fun aCreatedProjectLeavesNothingTyped() {
        val session = session()
        val actions = session.projectActions
        actions.startNew()
        val draft = actions.draft!!
        draft.name = "Greenhouse"
        // The core refuses: nothing typed is lost.
        phone.projectProblem = IllegalStateException()
        actions.create(draft)
        actions.closeNew()
        actions.startNew()
        assertSame(draft, actions.draft)
        phone.projectProblem = null
        actions.create(draft)
        compose.waitUntil(5_000) { actions.draft == null }
        actions.startNew()
        assertNotSame(draft, actions.draft)
        assertTrue(actions.draft!!.name.isEmpty())
    }
}
