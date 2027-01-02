package app.aitvaras.android

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.devicesForCommands
import app.aitvaras.android.session.hasLog
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.activity.ActivityScreen
import app.aitvaras.android.ui.projects.ProjectScreen
import app.aitvaras.android.ui.settings.AllowCommand
import app.aitvaras.android.ui.settings.SettingsScreen
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.ActivityOutcome
import uniffi.aitvaras_viewmodels.ActivityPatch
import uniffi.aitvaras_viewmodels.ActivityRow
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.ExplainTarget
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SettingsPatch

/** The log, the build caches and the allowed commands of another device (pages.md, "Activity" and "Builds"). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1400dp-xhdpi")
class UpkeepTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val server = phone.remote
    private val mac = SilentRemote().also { phone.remotes["mac"] = it }
    private val tablet = SilentRemote().also { phone.remotes["tablet"] = it }
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })

    init {
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
    }

    private fun row(id: String, name: String, link: DeviceLink = DeviceLink.ONLINE, mayUse: Boolean = true) =
        DeviceRow(id, name, id != "server", link, null, false, null, mayUse)

    private fun paired(vararg rows: DeviceRow) = phone.devices.onPatches(listOf(DevicesPatch.Reset(rows.toList())))

    private fun says(remote: SilentRemote, showsActivity: Boolean = true) = remote.details!!.onPatches(listOf(DevicePatch.Reset(DeviceDetails(
        "x", "1", DeviceUpdate.UpToDate, emptyList(), emptyList(), emptyList(), mayUse = true, showsActivity = showsActivity,
    ))))

    private fun project(id: String, folder: String? = null, general: Boolean = false) = ProjectRow(id, id.replaceFirstChar { it.uppercase() }, general, folder, null, null, null, null)

    private fun entry(seq: Int, tool: String = "pi.bash", command: Boolean = true) =
        ActivityRow(seq.toULong(), "id-$seq", tool, "Entry $seq", "ls", emptyList(), ActivityOutcome.SUCCEEDED, "Ran", null, null, System.currentTimeMillis().toULong(), command)

    private fun show(content: @androidx.compose.runtime.Composable () -> Unit) = compose.setContent { AitvarasTheme(dark = false) { content() } }

    private fun exists(text: String) = compose.onNodeWithText(text, substring = true).assertExists()

    private fun choose(name: String) {
        compose.onNodeWithText("Log of").performClick()
        compose.onNode(hasText(name) and androidx.compose.ui.test.isSelectable()).performClick()
        compose.waitForIdle()
    }

    @Test
    fun theLogOfAnotherDeviceShowsWhileItIsChosen() {
        phone.settings.onPatches(listOf(SettingsPatch.Reset(listOf(
            SettingRow("chats.explain.pi", "", "", SettingsPage.CHATS, "", SettingScope.ALL_DEVICES, SettingSensitivity.NORMAL, SettingControl.Toggle, "\"default\"", true),
        ))))
        paired(row("server", "Home server"), row("tablet", "Tablet"))
        says(server)
        show { ActivityScreen(session) }
        assertNull("nothing is asked for before it is chosen", server.log)
        choose("Home server")
        server.log!!.onPatches(listOf(ActivityPatch.Reset(listOf(entry(3)), 1uL, 0uL)))
        exists("Entry 3").performClick()
        compose.onNodeWithText("Explain").performClick()
        exists("It lists files.")
        assertEquals(listOf<ExplainTarget>(ExplainTarget.Activity(3uL)), server.explained)

        compose.onNodeWithContentDescription("Search activity").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("there")
        compose.mainClock.advanceTimeBy(500)
        exists("Found there")
        assertEquals(listOf("there"), server.searched)
        server.log!!.onPatches(listOf(ActivityPatch.Append(listOf(entry(4))), ActivityPatch.Counts(2uL, 0uL)))
        compose.waitForIdle()
        exists("Found there")

        choose("This phone")
        compose.onNodeWithText("Entry 3").assertDoesNotExist()
        assertTrue("its screen is closed", server.logWindows.single().ended)
        assertNull(session.deviceLog)
    }

    /** Its page clears its log after its own card; the phone's core has no part in it. */
    @Test
    fun theLogOfAnotherDeviceIsClearedOnItsPage() {
        paired(row("server", "Home server"))
        var open by mutableStateOf(true)
        show { if (open) CompositionLocalProvider(LocalDock provides DockState()) { SettingsScreen(session, "server") } }
        compose.onNodeWithText("Clear…").assertDoesNotExist()
        says(server)
        compose.onNodeWithText("Clear…").performScrollTo().performClick()
        compose.waitForIdle()
        assertEquals(30u, server.clearingDays)
        assertNull(phone.clearingDays)
        // The question comes while the page is closed, and waits for it.
        open = false
        compose.waitForIdle()
        server.clearer.confirm("card", "Remove entries on Home server")
        open = true
        exists("Remove entries on Home server")
        // A yes that doesn't arrive leaves the question.
        server.approveFails = CoreException.Unreachable("Home server is offline.")
        compose.onNodeWithText("Clear Entries").performClick()
        compose.waitForIdle()
        server.approveFails = null
        exists("Remove entries on Home server\n\nHome server is offline.")
        compose.onNodeWithText("Clear Entries").performClick()
        compose.waitForIdle()
        assertEquals(listOf("card") to emptyList<Any>(), server.approved to phone.answers)
        server.cleared.complete(2uL)
        exists("Cleared 2 entries.")

        // A no, and then it goes away.
        server.cleared = CompletableDeferred()
        compose.onNodeWithText("Clear…").performClick()
        compose.waitForIdle()
        server.clearer.confirm("second", "Remove more?")
        compose.onNodeWithText("Cancel").performClick()
        compose.waitForIdle()
        assertEquals(listOf("second"), server.denied)
        server.cleared.completeExceptionally(CoreException.Unreachable("Home server is offline."))
        exists("Home server is offline.")

        // One that doesn't arrive closes the question, too.
        server.cleared = CompletableDeferred()
        compose.onNodeWithText("Clear…").performClick()
        compose.waitForIdle()
        server.clearer.confirm("third", "Remove the rest?")
        server.denyFails = CoreException.Unreachable("No answer.")
        compose.onNodeWithText("Cancel").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Remove the rest?").assertDoesNotExist()
        exists("No answer.")
        paired(row("server", "Home server", DeviceLink.OFFLINE))
        compose.onNodeWithText("Clear…").assertIsNotEnabled()
    }

    @Test
    fun aLogThatCannotBeShownSaysWhy() {
        paired(row("server", "Home server"))
        says(server)
        show { ActivityScreen(session) }
        choose("Home server")
        server.log!!.onPatches(listOf(ActivityPatch.Reset(listOf(entry(3)), 1uL, 0uL)))
        exists("Entry 3")

        paired(row("server", "Home server", DeviceLink.OFFLINE))
        exists("Home server is offline.")
        compose.onNodeWithText("Entry 3").assertDoesNotExist()

        paired(row("server", "Home server", mayUse = false))
        exists("Home server doesn't allow this phone.")
        assertTrue(server.logWindows.all { it.ended })

        paired(row("server", "Home server"))
        compose.waitForIdle()
        assertEquals("it loads again by itself", 2, server.logWindows.size)
        says(server, showsActivity = false)
        exists("Home server needs an update to show its log here.")

        says(server)
        paired(row("server", "Home server").copy(unread = true))
        exists("Update this phone to see its log.")
        server.log!!.onPatches(listOf(ActivityPatch.Reset(listOf(entry(3)), 1uL, 0uL)))
        exists("Entry 3")

        paired()
        compose.onNodeWithText("Log of").assertDoesNotExist()
        assertNull(session.deviceLog)
    }

    @Test
    fun aPairedPhoneHasNoLogToChoose() {
        paired(row("tablet", "Tablet"), row("server", "Home server", DeviceLink.OFFLINE))
        assertEquals(listOf("server"), session.devices.filter { it.hasLog }.map { it.id })
    }

    @Test
    fun buildCachesShowPerDeviceAndClear() {
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project("garden")))))
        paired(row("server", "Home server"), row("mac", "Mac"), row("tablet", "Tablet"))
        says(server)
        says(mac, showsActivity = false)
        server.caches["garden"] = 5_000_000uL
        show { ProjectScreen(session, "garden") }
        exists("5.0 MB on Home server")
        exists("Mac needs an update to show this")
        compose.onNodeWithText("on Tablet", substring = true, ignoreCase = true).assertDoesNotExist()
        compose.onNodeWithText("Setup command").assertDoesNotExist()

        server.upkeepProblem = CoreException.Invalid("An agent works in this project.")
        compose.onNodeWithText("Clear").performScrollTo().performClick()
        compose.waitForIdle()
        assertEquals("An agent works in this project.", session.lastError)
        server.upkeepProblem = null
        compose.onNodeWithText("Clear").performClick()
        exists("Empty on Home server")
        compose.onNodeWithText("Clear").assertIsNotEnabled()
    }

    @Test
    fun aCommandIsAllowedWhereTheProjectHasAFolder() {
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project("general", general = true), project("garden")))))
        paired(row("server", "Home server"), row("mac", "Mac"))
        says(server)
        says(mac)
        server.projects!!.onPatches(listOf(ProjectsPatch.Reset(listOf(project("garden", "/srv/garden"), project("general", general = true)))))
        mac.projects!!.onPatches(listOf(ProjectsPatch.Reset(listOf(project("garden"), project("general", general = true)))))
        assertEquals(listOf("server"), session.devicesForCommands("garden").map { it.id })
        assertEquals(listOf("server", "mac"), session.devicesForCommands("general").map { it.id })

        var closed = false
        show { AllowCommand(session) { closed = true } }
        exists("For its folder on Home server.")
        compose.onNodeWithText("Allow").assertIsNotEnabled()
        compose.onNode(hasSetTextAction()).performTextInput("npm test && id")
        server.upkeepProblem = CoreException.Invalid("Only one command.")
        compose.onNodeWithText("Allow").assertIsEnabled().performClick()
        exists("Only one command.")
        assertFalse("what was typed stays", closed)
        exists("npm test && id")
        server.upkeepProblem = null
        compose.onNodeWithText("Allow").performClick()
        compose.waitForIdle()
        assertEquals(listOf("garden" to "npm test && id"), server.allowed)
        assertTrue(closed)
    }

    @Test
    fun noOtherDeviceTakesThePlaceOfOneThatGoesAway() {
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project("garden")))))
        paired(row("mac", "Mac"), row("server", "Home server"))
        says(server)
        says(mac)
        for (remote in listOf(server, mac)) remote.projects!!.onPatches(listOf(ProjectsPatch.Reset(listOf(project("garden", "/srv/garden")))))
        show { AllowCommand(session) {} }
        compose.onNodeWithText("Device").performClick()
        compose.onNodeWithText("Home server").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("npm test")
        compose.onNodeWithText("Allow").assertIsEnabled()

        paired(row("mac", "Mac"), row("server", "Home server", DeviceLink.OFFLINE))
        exists("Choose a device")
        compose.onNodeWithText("Allow").assertIsNotEnabled()
        paired(row("mac", "Mac"), row("server", "Home server"))
        compose.onNodeWithText("Allow").assertIsEnabled().performClick()
        compose.waitForIdle()
        assertEquals(listOf("garden" to "npm test"), server.allowed)
        assertTrue(mac.allowed.isEmpty())
    }

    @Test
    fun withNoDeviceInReachNoCommandCanBeAllowed() {
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project("garden")))))
        paired(row("server", "Home server"))
        says(server)
        server.projects!!.onPatches(listOf(ProjectsPatch.Reset(listOf(project("garden", "/srv/garden")))))
        paired(row("server", "Home server", DeviceLink.OFFLINE))
        show { AllowCommand(session) {} }
        exists("No device that can be reached has a folder for this project.")
        compose.onNode(hasSetTextAction()).performTextInput("npm test")
        compose.onNodeWithText("Allow").assertIsNotEnabled()
    }
}
