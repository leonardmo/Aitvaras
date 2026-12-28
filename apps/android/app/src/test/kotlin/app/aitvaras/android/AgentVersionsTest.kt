package app.aitvaras.android

import androidx.compose.foundation.layout.Column
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.settings.AgentInstall
import app.aitvaras.android.ui.settings.AgentVersions
import app.aitvaras.android.ui.settings.offersInstall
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
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.AgentProgram
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.UpdateTo

/** The CLIs' versions on a device's page (devices-and-sign-in.md, "Agent versions"). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class AgentVersionsTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null })
    private val device get() = session.devices.single()

    private val old = AgentProgram(
        ChatAgent.CLAUDE_CODE, "Claude Code", "Version 2.1.0. Aitvaras's own copy.", "Version 2.2.0 is available.",
        working = false, failed = false, update = "Update", goBack = "Go Back to 2.0.0", card = null, setUp = true, missing = false,
    )

    init {
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Home server", true, DeviceLink.ONLINE, null, false, null, true)))))
    }

    private fun says(vararg programs: AgentProgram) = phone.remote.details!!.onPatches(listOf(DevicePatch.Reset(DeviceDetails(
        "Home server", "1", DeviceUpdate.UpToDate, emptyList(), emptyList(), emptyList(), programs = programs.toList(),
    ))))

    @Test
    fun aRowUpdatesAndGoesBack() {
        says(old, old.copy(agent = ChatAgent.CODEX, title = "Codex", setUp = false))
        compose.setContent { AitvarasTheme(dark = false) { Column { AgentVersions(session, device) } } }
        compose.onNodeWithText("Version 2.1.0. Aitvaras's own copy.\nVersion 2.2.0 is available.").assertIsDisplayed()
        compose.onNodeWithText("Codex").assertDoesNotExist()
        assertEquals("opening the page looks for new versions", 1, phone.remote.looks)
        compose.onNodeWithText("Update").performClick()
        compose.onNodeWithText("Claude Code").performClick()
        compose.onNodeWithText("Go Back to 2.0.0").performClick()
        compose.waitForIdle()
        assertEquals(listOf(ChatAgent.CLAUDE_CODE to UpdateTo.NEWEST, ChatAgent.CLAUDE_CODE to UpdateTo.PREVIOUS), phone.remote.updates)
    }

    @Test
    fun theCardAndAFailureStandInThePage() {
        val waiting = old.copy(status = "Waiting for your approval.", update = null, goBack = null, card = "c")
        says(waiting)
        phone.remote.approvals!!.onPatches(listOf(ApprovalsPatch.Reset(listOf(ApprovalCardView(
            id = "c", title = "Update an agent's CLI", summary = "Update Claude Code", detail = "", projectName = null, canAllowForProject = false,
            conversation = false, createdMs = 0uL, chat = null,
        )))))
        compose.setContent { AitvarasTheme(dark = false) { Column { AgentVersions(session, device) } } }
        compose.onNodeWithText("Allow once").assertIsDisplayed()
        compose.onNodeWithText("Update").assertDoesNotExist()

        phone.remote.approvals!!.onPatches(listOf(ApprovalsPatch.Reset(emptyList())))
        val failed = "The update didn't work. Not enough space on the disk."
        says(old.copy(status = failed, failed = true, update = "Try Again"))
        compose.onNodeWithText("Allow once").assertDoesNotExist()
        compose.onNodeWithText(failed).assertIsDisplayed()
        compose.onNodeWithText("Try Again").performClick()
        compose.waitForIdle()
        assertEquals(listOf(ChatAgent.CLAUDE_CODE to UpdateTo.NEWEST), phone.remote.updates)
    }

    @Test
    fun aMissingCliIsInstalledFromAddAgent() {
        val missing = old.copy(line = "Not installed.", status = null, update = "Install", goBack = null, setUp = false, missing = true)
        assertTrue(missing.offersInstall)
        assertTrue(missing.copy(update = null, working = true).offersInstall)
        assertFalse("an older Aitvaras can't", missing.copy(update = null).offersInstall)
        compose.setContent { AitvarasTheme(dark = false) { AgentInstall(session, device, missing) } }
        compose.onNodeWithText("Claude Code isn't on Home server yet. Aitvaras can get its own copy from Anthropic.").assertIsDisplayed()
        compose.onNodeWithText("Install").performClick()
        compose.waitForIdle()
        assertEquals(listOf(ChatAgent.CLAUDE_CODE to UpdateTo.NEWEST), phone.remote.updates)
    }
}
