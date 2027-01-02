package app.aitvaras.android

import org.junit.Assert.assertFalse
import uniffi.aitvaras_viewmodels.MirrorsPatch
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.ProjectMirrors
import kotlinx.coroutines.CompletableDeferred
import androidx.compose.runtime.snapshots.Snapshot
import app.aitvaras.android.ui.chats.line
import app.aitvaras.android.ui.chats.trouble
import app.aitvaras.android.ui.chat.loading
import app.aitvaras.android.ui.chat.ChatScreen
import app.aitvaras.android.ui.chat.Composer
import app.aitvaras.android.ui.DockFace.Instead.Why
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
import app.aitvaras.android.ui.chats.ChatDeletion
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
            phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, nextStart = { _, _ -> null }, projectStatus = status, cardDesk = { NoCards },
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
        val session = session(chat("a", ChatState.RUNNING).copy(restricted = true))
        compose.setContent { AitvarasTheme(dark = false) { ChatMenu(session, session.devices.first(), session.devices.first().chat("a")!!) {} } }
        for (off in listOf("Allow cloud models…", "Don't start by itself", "Archive", "Review this")) compose.onNodeWithText(off).assertIsNotEnabled()
        compose.onAllNodes(hasText("Once this turn has ended")).assertCountEquals(4)
        for (on in listOf("Rename", "Choose glyph", "Move to…", "New subchat", "Delete…")) compose.onNodeWithText(on).assertIsEnabled()
        // Its device goes away while the menu is open.
        compose.runOnIdle { devices("mac" to DeviceLink.OFFLINE, "server" to DeviceLink.ONLINE) }
        for (off in listOf("Rename", "Choose glyph", "Move to…", "New subchat", "Archive")) compose.onNodeWithText(off).assertIsNotEnabled()
        compose.onNodeWithText("mac is offline").assertExists()
        compose.onNodeWithText("Once this turn has ended").assertDoesNotExist()
    }

    /** One question, where the user is, and it follows what the chat does (launch-and-notices.md). */
    @Test
    fun deletingAsksInADialogAndOpensANewChatInTheProject() {
        val session = session(chat("a", ChatState.RUNNING))
        val mac = session.devices.first()
        session.open(mac, "a")
        compose.setContent { AitvarasTheme(dark = false) { ChatMenu(session, mac, mac.chat("a")!!) {} } }
        compose.onNodeWithText("Delete…").performClick()
        compose.onNodeWithText("Delete “Chat a”?").assertExists()
        compose.onNodeWithText("Its messages and attached files are deleted on mac, and every copy with them.", substring = true).assertExists()
        compose.runOnIdle { devices("mac" to DeviceLink.OFFLINE, "server" to DeviceLink.ONLINE) }
        compose.onNodeWithText("mac is offline, so the chat can't be deleted now.", substring = true).assertExists()
        compose.onNodeWithText("Delete").assertIsNotEnabled()
        compose.runOnIdle { devices("mac" to DeviceLink.ONLINE, "server" to DeviceLink.ONLINE) }
        compose.onNodeWithText("Stop and Delete").performClick()
        compose.runOnIdle {
            assertEquals(listOf("a" to true), phone.remotes["mac"]!!.deleted)
            assertNull(session.chat)
            assertEquals("p", session.newChat!!.project.id)
        }
    }

    @Test
    fun whatTheDeleteDialogSays() {
        fun deletion(state: ChatState = ChatState.SEEN, away: String? = null, subchats: Boolean = false, command: Boolean = false) =
            ChatDeletion("Plans", state, "Home server", away, subchats, command)
        assertEquals(listOf("Delete", null, true, false), deletion().run { listOf(action, note, possible, stops) })
        assertTrue(deletion(subchats = true).lost.endsWith("every copy with them. Its subchats stay."))
        for (state in listOf(ChatState.RUNNING, ChatState.NEEDS_YOU))
            assertEquals(listOf("Stop and Delete", "It is still working and is stopped first.", true, true), deletion(state).run { listOf(action, note, possible, stops) })
        assertEquals(listOf("Delete", false), deletion(ChatState.RUNNING, away = "Home server is offline").run { listOf(action, possible) })
        assertEquals(false, deletion(ChatState.MOVING).possible)
        // A command the user started ends with its chat.
        val command = "The command that still runs in it is stopped too."
        assertEquals(listOf("Delete", command, false), deletion(command = true).run { listOf(action, note, stops) })
        assertEquals("It is still working and is stopped first. $command", deletion(ChatState.RUNNING, command = true).note)
        assertFalse(deletion(away = "Home server is offline", command = true).note!!.contains(command))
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
        assertEquals(DockFace.Instead(open, Why.Moving), DockFace.of(session))
        compose.setContent { AitvarasTheme(dark = false) { InsteadOfComposer(session, open, Why.Moving) } }
        compose.onNodeWithText("Moving to another device…").assertExists()
        compose.onNodeWithText("Unarchive").assertDoesNotExist()
        // The move failed: the composer is back.
        compose.runOnIdle { phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a"))))) }
        assertEquals(DockFace.Write(open), DockFace.of(session))
    }

    /** The line still fades out after Unarchive, and must not turn into another one. */
    @Test
    fun anUnarchivedChatNeverSaysThatItMoves() {
        val session = session(chat("a").copy(archived = true))
        session.open(session.devices.first(), "a")
        val face = DockFace.of(session) as DockFace.Instead
        compose.setContent { AitvarasTheme(dark = false) { InsteadOfComposer(session, face.chat, face.why) } }
        compose.runOnIdle { phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a"))))) }
        compose.onNodeWithText("This chat is archived.").assertExists()
        assertEquals(DockFace.Write(face.chat), DockFace.of(session))
    }

    @Test
    fun aCopySaysWhyItsDeviceIsAway() {
        val session = session()
        phone.mirrors!!.onPatches(listOf(MirrorsPatch.Reset(listOf(MirroredChat(chat("a"), "mac", "mac", null)))))
        session.open(null, "a")
        compose.setContent { AitvarasTheme(dark = false) { InsteadOfComposer(session, session.chat!!, Why.Copy) } }
        fun says(text: String) = compose.onNodeWithText("A copy. $text").assertExists()
        says("mac runs this chat.")
        for ((link, text) in listOf(DeviceLink.CONNECTING to "Connecting to mac…", DeviceLink.OFFLINE to "mac is offline.", DeviceLink.UPDATE_NEEDED to "mac needs an update.")) {
            compose.runOnIdle { devices("mac" to link) }
            says(text)
        }
        compose.runOnIdle { phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "mac", true, DeviceLink.UPDATE_NEEDED, null, true, null, true))))) }
        says("This phone needs an update to sync with mac.")
        compose.runOnIdle { phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "mac", true, DeviceLink.ONLINE, null, false, null, false))))) }
        says("mac doesn't allow this phone.")
        // The copy knows its name before the device has told it.
        compose.runOnIdle { phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "Unnamed device", true, DeviceLink.CONNECTING, null, false, null, true))))) }
        says("Connecting to mac…")
    }

    @Test
    fun aSlowChatSaysWhatItWaitsFor() {
        val session = session(chat("a"))
        val mac = session.devices.first()
        session.open(mac, "a")
        compose.mainClock.autoAdvance = false
        compose.setContent { AitvarasTheme(dark = false) { CompositionLocalProvider(LocalDock provides DockState()) { ChatScreen(session, session.chat!!) } } }
        compose.mainClock.advanceTimeBy(1_000)
        compose.onNodeWithText("Getting the chat from mac…").assertExists()
        val live = TranscriptLive(state = ChatState.SEEN, queue = emptyList(), stop = null, nextWakeupMs = null)
        compose.runOnUiThread {
            phone.remotes["mac"]!!.transcripts["a"]!!.onPatches(listOf(TranscriptPatch.Reset(emptyList(), 0uL, 0uL, live, null)))
            Snapshot.sendApplyNotifications()
        }
        compose.mainClock.advanceTimeBy(100)
        compose.onNodeWithText("Getting the chat from mac…").assertDoesNotExist()
        devices("mac" to DeviceLink.CONNECTING)
        assertEquals("Connecting to mac…", mac.loading("a"))
        devices("mac" to DeviceLink.OFFLINE)
        assertEquals("mac can't be reached now. The chat comes when it's back.", mac.loading("a"))
        devices("mac" to DeviceLink.UPDATE_NEEDED)
        assertEquals("mac needs an update.", mac.loading("a"))
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "mac", true, DeviceLink.ONLINE, null, false, null, false)))))
        assertEquals("mac doesn't allow this phone.", mac.loading("a"))
        // The list says the same, instead of calling each of them offline.
        devices("mac" to DeviceLink.CONNECTING)
        assertEquals("Connecting to mac…", session.allChats.single().line)
    }

    /** #744: a newer version on the other device sends something this one can't read. */
    @Test
    fun anUnreadableChatSaysToUpdateThisPhone() {
        val session = session(chat("a"))
        val mac = session.devices.first()
        fun unread(vararg chats: String) = phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(
            DeviceRow("mac", "mac", true, DeviceLink.ONLINE, null, false, null, true, unread = chats.isNotEmpty(), unreadChats = chats.toList()),
        ))))
        assertNull(mac.trouble(copies = false))
        unread("a")
        assertEquals("Update this phone to see everything from mac", mac.trouble(copies = false))
        assertEquals("Getting the chat from mac…", mac.loading("b"))
        session.open(mac, "a")
        compose.mainClock.autoAdvance = false
        compose.setContent { AitvarasTheme(dark = false) { CompositionLocalProvider(LocalDock provides DockState()) { Box { ChatScreen(session, session.chat!!); Composer(session, session.chat!!) } } } }
        compose.mainClock.advanceTimeBy(1_000)
        compose.onNodeWithText("Update this phone to see this chat.").assertExists()
        compose.onNodeWithText("Update this phone to see all of this chat.").assertDoesNotExist()
        // A part is there: it stays, with the line above the message box.
        val live = TranscriptLive(state = ChatState.SEEN, queue = emptyList(), stop = null, nextWakeupMs = null)
        compose.runOnUiThread {
            phone.remotes["mac"]!!.transcripts["a"]!!.onPatches(listOf(TranscriptPatch.Reset(emptyList(), 0uL, 0uL, live, null)))
            Snapshot.sendApplyNotifications()
        }
        compose.mainClock.advanceTimeBy(500)
        compose.onNodeWithText("Update this phone to see this chat.").assertDoesNotExist()
        compose.onNodeWithText("Update this phone to see all of this chat.").assertExists()
        compose.runOnUiThread { unread(); Snapshot.sendApplyNotifications() }
        compose.mainClock.advanceTimeBy(500)
        compose.onNodeWithText("Update this phone to see all of this chat.").assertDoesNotExist()
        assertNull(mac.trouble(copies = false))
    }

    @Test
    fun aChatThatIsThereAtOnceSaysNothing() {
        var comes by mutableStateOf(true)
        compose.mainClock.autoAdvance = false
        compose.setContent { AitvarasTheme(dark = false) { Box(Modifier) { LoadingChat("Getting it", comes) } } }
        compose.mainClock.advanceTimeBy(300)
        compose.onNodeWithText("Getting it").assertDoesNotExist()
        compose.mainClock.advanceTimeBy(400)
        compose.onNodeWithText("Getting it").assertExists()
        comes = false
        compose.mainClock.advanceTimeBy(100)
        compose.onNodeWithText("Getting it").assertExists()
    }

    @Test
    fun aNewProjectKeepsWhatWasTyped() {
        val session = session()
        val actions = session.projectActions
        actions.startNew()
        val draft = actions.draft!!
        draft.name = "Greenhouse"
        draft.setFolder("server", "/srv/greenhouse", true)
        draft.mirrors = ProjectMirrors.Selected(listOf("this-phone", "server"))
        draft.runsOn = NewChatsRunOn.Device("server")
        actions.closeNew()
        assertNull(actions.draft)
        // Unpaired meanwhile: its folder would be asked for on a device that isn't there.
        devices("mac" to DeviceLink.ONLINE)
        actions.startNew()
        assertSame(draft, actions.draft)
        assertEquals("Greenhouse" to setOf("mac"), draft.name to draft.folders.keys)
        assertEquals("this phone is no paired device, but stays", ProjectMirrors.Selected(listOf("this-phone")), draft.mirrors)
        assertEquals(NewChatsRunOn.ThisDevice, draft.runsOn)
        draft.mirrors = ProjectMirrors.Selected(listOf("server"))
        actions.startNew()
        assertEquals("not on all devices", ProjectMirrors.Off, draft.mirrors)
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

    /** The user went on to something else while the device was slow. */
    @Test
    fun aProjectCreatedAfterItsSheetClosedOpensNothing() {
        val session = session()
        val actions = session.projectActions
        actions.startNew()
        val draft = actions.draft!!
        draft.name = "Greenhouse"
        phone.projectWait = CompletableDeferred()
        actions.create(draft)
        actions.closeNew()
        phone.projectWait!!.complete(Unit)
        // Its row never comes here, so the app stops waiting for it after a second.
        compose.mainClock.autoAdvance = true
        val end = System.currentTimeMillis() + 2_000
        compose.waitUntil(5_000) { session.newChat != null || System.currentTimeMillis() > end }
        assertNull(session.newChat)
        actions.startNew()
        assertNotSame("the next project starts empty", draft, actions.draft)
        assertTrue("a second tap on Create makes no second project", draft.creating)
        assertEquals(1, phone.created)
    }
}
