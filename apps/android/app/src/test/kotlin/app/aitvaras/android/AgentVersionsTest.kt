package app.aitvaras.android

import androidx.compose.foundation.layout.Column
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.ui.chat.DecisionCards
import app.aitvaras.android.ui.chat.countedBelow
import uniffi.aitvaras_viewmodels.CoreException
import app.aitvaras.android.ui.settings.AgentInstall
import app.aitvaras.android.ui.settings.AgentVersions
import app.aitvaras.android.ui.chat.ModelChip
import app.aitvaras.android.ui.chat.RunSettings
import app.aitvaras.android.ui.settings.installCommand
import app.aitvaras.android.ui.settings.offersInstall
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
import uniffi.aitvaras_viewmodels.AgentProgram
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.OutdatedAgent
import uniffi.aitvaras_viewmodels.ToolRow
import uniffi.aitvaras_viewmodels.UpdateTo

/** The CLIs' versions on a device's page (devices-and-sign-in.md, "Agent versions"). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class AgentVersionsTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })
    private val device get() = session.devices.single()

    private val old = AgentProgram(
        ChatAgent.CLAUDE_CODE, "Claude Code", "Version 2.1.0. Aitvaras's own copy.", "2.1.0", null, "Version 2.2.0 is available.",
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

    /** #565: a report names the program, not the agent's title. */
    @Test
    fun aMissingAgentShowsItsInstallCommand() {
        val tools = listOf(ToolRow("claude", false, "install claude", ""), ToolRow("codex", true, null, ""))
        assertEquals("install claude", ChatAgent.CLAUDE_CODE.installCommand(tools))
        assertNull(ChatAgent.CODEX.installCommand(tools))
        assertNull(ChatAgent.CLAUDE_CODE.installCommand(emptyList()))
    }

    /** #565: the first report may come after the composer opened. */
    @Test
    fun theModelsFillInOnceTheDeviceToldThem() {
        compose.setContent { AitvarasTheme(dark = false) { ModelChip(RunSettings(device, emptyList(), ChatAgent.CLAUDE_CODE, "", "", ChatMode.ASK, {}, {}, {}, {}, {})) {} } }
        compose.onNodeWithContentDescription("Claude Code").assertExists()
        phone.remote.models = mapOf(ChatAgent.CLAUDE_CODE to listOf(ChatModel("sonnet", "Sonnet", "", emptyList(), null, isDefault = true, more = false)))
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Home server", true, DeviceLink.ONLINE, null, false, null, true, agentsReported = 1u)))))
        compose.onNodeWithContentDescription("Claude Code, Sonnet").assertExists()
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

    /** The card in a chat (transcript-and-cards.md, "An outdated agent"). */
    @Test
    fun aChatSaysOncePerVersionThatItsCliIsOutdated() {
        val title = "Home server needs a Claude Code update for Opus 6"
        phone.remote.outdated = OutdatedAgent(title, "It is version 2.1.0. Chats there go on working with it.", "2.1.0", stays = false)
        phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(ChatSummary(
            "c", "p", "A chat", "bug", false, "Claude Code", ChatAgent.CLAUDE_CODE, null, ChatState.FINISHED, false, 1uL,
            ChatMode.AUTO, true, null, null, emptyList(), null, parent = null, stuck = null,
        )))))
        val outdated = phone.remote.outdated
        phone.remote.outdated = null
        says(old)
        compose.setContent { AitvarasTheme(dark = false) { DecisionCards(session, device, "c", Transcript { }, emptyList()) } }
        compose.onNodeWithText(title).assertDoesNotExist()
        // A device reports its newer model once the chat is open.
        phone.remote.outdated = outdated
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Home server", true, DeviceLink.ONLINE, null, false, null, true, agentsReported = 1u)))))
        compose.onNodeWithText(title).assertIsDisplayed()
        compose.onNodeWithText("Not now").performClick()
        compose.waitForIdle()
        compose.onNodeWithText(title).assertDoesNotExist()
        assertEquals(listOf("2.1.0"), phone.remote.hidden)

        // The next version is said once more, and Open Settings leads to its page.
        phone.remote.outdated = phone.remote.outdated!!.copy(version = "2.1.1")
        says(old.copy(version = "2.1.1"))
        compose.onNodeWithText("Open Settings").performClick()
        compose.waitForIdle()
        assertEquals(listOf("2.1.0", "2.1.1"), phone.remote.hidden)
        assertEquals("server", session.settingsPage)
        compose.onNodeWithText(title).assertDoesNotExist()

        // Too old to work: nothing puts it away.
        phone.remote.outdated = OutdatedAgent("Claude Code on Home server is too old", "It is version 2.0.0.", "2.0.0", stays = true)
        says(old.copy(version = "2.0.0", needs = "2.1.0"))
        compose.onNodeWithText("Claude Code on Home server is too old").assertIsDisplayed()
        compose.onNodeWithText("Not now").assertDoesNotExist()
        compose.onNodeWithText("Open Settings").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Claude Code on Home server is too old").assertIsDisplayed()

        // The device is away: its page couldn't update it now.
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Home server", true, DeviceLink.OFFLINE, null, false, null, true)))))
        compose.onNodeWithText("Claude Code on Home server is too old").assertDoesNotExist()
    }

    /** A project's own list (mcp-servers.md): offered once, as on the Mac. A failed answer leaves the offer. */
    @Test
    fun aProjectsOwnServersAreOfferedOnce() {
        val title = "This project lists 2 MCP servers"
        phone.remote.listed = listOf("files", "tracker")
        val transcript = Transcript { }
        compose.setContent { AitvarasTheme(dark = false) { DecisionCards(session, device, "c", transcript, emptyList()) } }
        compose.onNodeWithText(title).assertIsDisplayed()
        compose.onNodeWithText("files, tracker").assertIsDisplayed()
        assertEquals(1, countedBelow(device, "c", transcript, emptyList()).size)

        fun link(link: DeviceLink) = phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Home server", true, link, null, false, null, true)))))
        link(DeviceLink.OFFLINE)
        compose.onNodeWithText(title).assertDoesNotExist()
        link(DeviceLink.ONLINE)
        compose.onNodeWithText(title).assertIsDisplayed()

        phone.remote.listedProblem = CoreException.Unreachable("Home server is offline.")
        compose.onNodeWithText("Not Now").performClick()
        compose.waitForIdle()
        assertEquals("Home server is offline.", session.lastError)
        compose.onNodeWithText(title).assertIsDisplayed()

        phone.remote.listedProblem = null
        compose.mainClock.advanceTimeBy(8_100)
        compose.onNodeWithText("Review").performClick()
        compose.waitForIdle()
        assertEquals(listOf(true), phone.remote.offerAnswers)
        compose.onNodeWithText(title).assertDoesNotExist()
        assertEquals(0, countedBelow(device, "c", transcript, emptyList()).size)
    }
}
