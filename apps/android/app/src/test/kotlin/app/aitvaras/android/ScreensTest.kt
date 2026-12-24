package app.aitvaras.android

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.unit.dp
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.BackLayer
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.SendThenStop
import app.aitvaras.android.ui.chat.KeptMessages
import app.aitvaras.android.ui.chat.MarkdownView
import app.aitvaras.android.ui.chat.RequestCard
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.android.ui.chat.cardRoom
import app.aitvaras.android.ui.chat.shortened
import app.aitvaras.tokens.AitvarasTokens as T
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_ffi.MemoryScreenSubscription
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_ffi.ScreenSubscription
import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_viewmodels.ActivityListener
import uniffi.aitvaras_viewmodels.ApprovalsListener
import uniffi.aitvaras_viewmodels.ChatsListener
import uniffi.aitvaras_viewmodels.ColumnAlignment
import uniffi.aitvaras_viewmodels.DeviceKeyStore
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceListener
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesListener
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.GroupListener
import uniffi.aitvaras_viewmodels.McpServersListener
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.MdSpan
import uniffi.aitvaras_viewmodels.MemoryFilter
import uniffi.aitvaras_viewmodels.MemoryListener
import uniffi.aitvaras_viewmodels.MirrorsListener
import uniffi.aitvaras_ffi.NoHandle
import uniffi.aitvaras_viewmodels.PermissionsListener
import uniffi.aitvaras_viewmodels.ProjectsListener
import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsListener
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SettingsPatch
import uniffi.aitvaras_viewmodels.SpanKind
import uniffi.aitvaras_viewmodels.TurnAction
import uniffi.aitvaras_viewmodels.WindowRequest

/** A device that never sends anything. */
private class SilentRemote : RemoteCore(NoHandle) {
    override fun subscribeApprovals(listener: ApprovalsListener) = ScreenSubscription(NoHandle)
    override fun subscribeChats(listener: ChatsListener) = ScreenSubscription(NoHandle)
    override fun subscribeDevice(listener: DeviceListener) = ScreenSubscription(NoHandle)
    override fun subscribeProjects(listener: ProjectsListener) = ScreenSubscription(NoHandle)
    override fun subscribeSettings(listener: SettingsListener) = ScreenSubscription(NoHandle)
}

/** A core with nothing in it, whose devices the test names. */
private class SilentCore : AitvarasCore(NoHandle) {
    lateinit var devices: DevicesListener
    lateinit var settings: SettingsListener
    var problem: Exception? = null
    override suspend fun connectDevices(keys: DeviceKeyStore, peersPath: String, deviceName: String, appVersion: String) = problem?.let { throw it } ?: ""
    override fun device(device: String): RemoteCore = SilentRemote()
    override fun subscribeActivity(window: WindowRequest, listener: ActivityListener) = WindowScreenSubscription(NoHandle)
    override fun subscribeDevices(listener: DevicesListener) = ScreenSubscription(NoHandle).also { devices = listener }
    override fun subscribeGroup(listener: GroupListener) = ScreenSubscription(NoHandle)
    override fun subscribeMcpServers(listener: McpServersListener) = ScreenSubscription(NoHandle)
    override fun subscribeMemories(filter: MemoryFilter, listener: MemoryListener) = MemoryScreenSubscription(NoHandle)
    override fun subscribeMirrors(listener: MirrorsListener) = ScreenSubscription(NoHandle)
    override fun subscribePermissions(listener: PermissionsListener) = ScreenSubscription(NoHandle)
    override fun subscribeProjects(listener: ProjectsListener) = ScreenSubscription(NoHandle)
    override fun subscribeSettings(projectId: String?, listener: SettingsListener) = ScreenSubscription(NoHandle).also { settings = listener }
}

private object NoKeys : DeviceKeyStore {
    override fun load(name: String): ByteArray? = null
    override fun store(name: String, value: ByteArray) = Unit
}

/** Whole screens with contents that once crashed them, or hid what matters. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class ScreensTest {
    @get:Rule
    val compose = createComposeRule()

    private fun span(text: String) = listOf(MdSpan(text, SpanKind.TEXT, false, false, false, null, null))

    @Test
    fun aTableShowsAlsoInAQuoteAndWiderThanTheScreen() {
        fun table(cell: String) = MdBlockKind.Table(listOf(ColumnAlignment.LEFT, ColumnAlignment.RIGHT), listOf(span("Name"), span("Size")), listOf(listOf(span(cell), span("12"))))
        val wide = "a name that takes much more than one line of a phone has room for, all of it in one cell"
        compose.setContent {
            AitvarasTheme(dark = false) {
                Column { MarkdownView(listOf(MdBlock(0u, 0u, null, table("a.txt")), MdBlock(1u, 0u, null, table("b.txt")), MdBlock(0u, 0u, null, table(wide))), T.Color.Text.primary()) }
            }
        }
        for (text in listOf("a.txt", "b.txt", wide)) compose.onNodeWithText(text).assertExists()
        // What is left of the width is shared out, so a small table fills it.
        val right = compose.onAllNodes(hasText("Size")).fetchSemanticsNodes().first().boundsInRoot.right
        assertTrue("ends at $right", right / compose.density.density > 300)
    }

    /** Compose crashes on what is higher or wider than it can lay out. */
    @Test
    fun veryLongCodeAndCellsShow() {
        val table = MdBlockKind.Table(listOf(ColumnAlignment.LEFT), listOf(span("Name")), listOf(listOf(span("x".repeat(20_000)))))
        val code = MdBlockKind.Code(null, List(8_000) { "line $it" }.joinToString("\n"), false)
        compose.setContent { AitvarasTheme(dark = false) { Column(Modifier.verticalScroll(rememberScrollState())) { MarkdownView(listOf(MdBlock(0u, 0u, null, table), MdBlock(0u, 0u, null, code)), T.Color.Text.primary()) } } }
        compose.onNodeWithText("Name").assertExists()
        assertEquals("a\nb", shortened("a\nb"))
        assertEquals(1_501, shortened(List(8_000) { "x" }.joinToString("\n")).lines().size)
    }

    /** An archived chat has no composer, so its bar shows what this phone still keeps for it (#345). */
    @Test
    fun aKeptMessageCanBeDeletedWithoutAComposer() {
        val actions = mutableListOf<TurnAction>()
        val queue = listOf(QueuedMessage("a", "Kept", false, "Server", true), QueuedMessage("b", "On the server", false, null), QueuedMessage("c", "Later", false, "Server"))
        compose.setContent { AitvarasTheme(dark = false) { Column { KeptMessages(queue) { actions += it } } } }
        compose.onNodeWithText("Kept").assertExists()
        compose.onNodeWithText("Not delivered: the project was deleted").assertExists()
        compose.onNodeWithText("Queued until you unarchive this chat").assertExists()
        compose.onNodeWithText("On the server").assertDoesNotExist()
        compose.onNodeWithContentDescription("Edit").assertDoesNotExist()
        compose.onAllNodes(hasContentDescription("Delete"))[0].performClick()
        assertEquals(listOf<TurnAction>(TurnAction.DeleteQueued("a")), actions)
    }

    @Test
    fun aDoubleTapOnSendDoesNotStop() {
        var now = 10L
        val presses = SendThenStop { now }
        assertTrue(presses.mayStop())
        presses.sent()
        now += 200
        assertFalse(presses.mayStop())
        now += 400
        assertTrue(presses.mayStop())
    }

    @Test
    fun twoDevicesOfOneNameCanBothBeOffline() {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES")
        val core = SilentCore()
        val session = Session(core, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined))
        runBlocking { session.connect(NoKeys, File("peers"), "Phone", "0") }
        core.devices.onPatches(listOf(DevicesPatch.Reset(listOf("1", "2").map { DeviceRow(it, "Server", false, DeviceLink.OFFLINE, null, false, null, null) })))
        compose.setContent { AitvarasTheme(dark = false) { CompositionLocalProvider(LocalDock provides DockState()) { BackLayer(session) } } }
        assertEquals(2, compose.onAllNodes(hasText("Server is offline")).fetchSemanticsNodes().size)
    }

    /** After a restart the Keystore can be busy: that must not switch "Stay connected" off, which nothing but the open app would undo. */
    @Test
    fun aKeyThatCantBeReadYetSwitchesNothingOff() {
        val context = RuntimeEnvironment.getApplication()
        val core = SilentCore()
        val session = Session(core, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined))
        fun stay(on: Boolean) = core.settings.onPatches(listOf(SettingsPatch.Reset(listOf(
            SettingRow(Session.STAY_CONNECTED, "", "", SettingsPage.DEVICE, "", SettingScope.THIS_DEVICE, SettingSensitivity.USER_ONLY, SettingControl.Toggle, "$on", on),
        ))))
        stay(true)
        core.problem = Exception("busy")
        runBlocking { session.connect(NoKeys, File("peers"), "Phone", "0") }
        assertTrue(session.devicesProblem != null)
        assertEquals("not known yet", null, session.staysConnected)
        stay(false)
        assertEquals("the user's word counts all the same", false, session.staysConnected)

        stay(true)
        core.problem = null
        runBlocking { session.connect(NoKeys, File("peers"), "Phone", "0") }
        core.devices.onPatches(listOf(DevicesPatch.Reset(emptyList())))
        assertEquals("nothing to hear from", false, session.staysConnected)
        core.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("1", "Server", false, DeviceLink.OFFLINE, null, false, null, null)))))
        assertEquals(true, session.staysConnected)
    }

    /** Above the keyboard, a tall request starts below the header; its buttons take scrolling. */
    @Test
    fun aRequestIsReadableAboveTheKeyboard() {
        val header = 100
        val taken = mutableStateOf(90)
        val request = RequestContent(R.drawable.sym_terminal, "Run a command", "Cleans up", command = List(30) { "rm part-$it" }.joinToString("\n"))
        compose.setContent {
            AitvarasTheme(dark = false) {
                Box(Modifier.fillMaxSize()) {
                    Box(Modifier.align(Alignment.BottomCenter).offset(y = -taken.value.dp).cardRoom { (header + taken.value).dp.roundToPx() }) {
                        Column(Modifier.verticalScroll(rememberScrollState())) { RequestCard(request, "Website on Server", false, CardInputs(), deny = {}, approve = {}) }
                    }
                }
            }
        }
        for (dock in listOf(90, 420)) {
            taken.value = dock
            compose.waitForIdle()
            val top = compose.onNodeWithText("Run a command").getUnclippedBoundsInRoot().top
            assertTrue("$dock: starts at $top", top >= header.dp)
        }
        compose.onNodeWithText("Allow once").performScrollTo()
        assertTrue(compose.onNodeWithText("Allow once").getUnclippedBoundsInRoot().bottom <= (740 - 420).dp)
    }
}
