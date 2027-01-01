package app.aitvaras.android

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasScrollToNodeAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.ProjectDraft
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.chat.Proposal
import app.aitvaras.android.ui.chat.ToolMarks
import app.aitvaras.android.ui.chat.connects
import app.aitvaras.android.ui.settings.AddServer
import app.aitvaras.android.ui.settings.ServerWords
import app.aitvaras.android.ui.settings.ServersPage
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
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
import uniffi.aitvaras_viewmodels.McpToolRow
import uniffi.aitvaras_viewmodels.McpProjectSwitch
import uniffi.aitvaras_ffi.NoHandle
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.McpServerKind
import uniffi.aitvaras_viewmodels.McpServerRow
import uniffi.aitvaras_viewmodels.McpServersPatch
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.ProposalChangeView
import uniffi.aitvaras_viewmodels.ProposalConnectView
import uniffi.aitvaras_viewmodels.ProposalCredential
import uniffi.aitvaras_viewmodels.ProposalServerView
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.ToolMarkKind
import uniffi.aitvaras_viewmodels.ToolMarkView

/** Connecting a hosted MCP server from a chat, adding one in Settings, and choosing them for a new project (#534). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class ConnectServerTest {
    @get:Rule
    val compose = createComposeRule()

    private class Remote : RemoteCore(NoHandle) {
        val decided = mutableListOf<Boolean>()
        val declined = mutableListOf<String>()

        override suspend fun decideProposal(id: String, revision: UInt, approve: Boolean, credentials: List<ProposalCredential>) {
            decided += approve
        }

        override suspend fun declineProposalServer(proposal: String, server: String) {
            declined += server
        }
    }

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })
    private val remote = Remote()

    private val connect = ProposalConnectView("Tracker", "https://mcp.xn--trcker-bua.example/a/long/path", "All projects", "Home server", listOf("X-Account: work"))
    private val asks = ProposalView("p", 1u, "pending", false, listOf(ProposalChangeView("MCP server", "", "Tracker", "It isn't encrypted.", connect)), emptyList(), emptyList())
    private fun server(status: String, needsSignIn: Boolean = false, keys: List<String> = emptyList(), problem: String? = null, tools: List<ToolMarkView> = emptyList()) =
        ProposalServerView("s", "Tracker", status, tools, hosted = true, needsSignIn = needsSignIn, keys = keys, otherKeys = emptyList(), hasKey = false, problem = problem)

    private var proposal by mutableStateOf(asks)

    private fun card() = compose.setContent { AitvarasTheme(dark = false) { Column { Proposal(session, remote, proposal) } } }

    @Test
    fun theCardShowsAllThatConnectApproves() {
        card()
        for (text in listOf("Connect Tracker?", "All projects, on Home server", connect.address, "X-Account: work", "It isn't encrypted.")) compose.onNodeWithText(text).assertIsDisplayed()
        compose.mainClock.advanceTimeBy(2_000)
        compose.onNodeWithText("Not Now").performClick()
        compose.waitForIdle()
        assertEquals(listOf(false), remote.decided)
    }

    @Test
    fun connectApprovesIt() {
        card()
        compose.mainClock.advanceTimeBy(2_000)
        assertEquals("nothing before the tap", emptyList<Boolean>(), remote.decided)
        compose.onNodeWithText("Connect").performClick()
        compose.waitForIdle()
        assertEquals(listOf(true), remote.decided)
    }

    @Test
    fun itsTitleFollowsTheStep() {
        card()
        val tools = (1..10).map { ToolMarkView("tool$it", ToolMarkKind.READ) }
        val steps = listOf(
            emptyList<ProposalServerView>() to "Connecting Tracker…",
            listOf(server("waiting")) to "Connecting Tracker…",
            listOf(server("waiting", keys = listOf("Authorization"))) to "Tracker needs a key",
            listOf(server("waiting", needsSignIn = true)) to "Sign in to Tracker",
            listOf(server("waiting", needsSignIn = true, problem = "No answer.")) to "Tracker isn't connected",
            listOf(server("failed", problem = "No answer.")) to "Tracker isn't connected",
            listOf(server("enabled", tools = tools)) to "Tracker is connected",
        )
        for ((servers, title) in steps) {
            proposal = asks.copy(status = "approved", servers = servers)
            compose.onNodeWithText(title).assertIsDisplayed()
        }
        compose.onNodeWithText("tool1, tool2, tool3, tool4, tool5, tool6, tool7, tool8 and 2 more").assertIsDisplayed()
        compose.onNodeWithText("Not Now").assertDoesNotExist()
        proposal = asks.copy(status = "approved", servers = listOf(server("waiting", needsSignIn = true)))
        compose.onNodeWithText("Not Now").performClick()
        compose.waitForIdle()
        assertEquals(listOf("s"), remote.declined)
    }

    /** With other changes in it, or turned down, a proposal stays the general card. */
    @Test
    fun onlyAProposalAboutOneHostedServerIsAConnectCard() {
        assertEquals(connect, asks.connects)
        assertNull(asks.copy(status = "rejected").connects)
        assertNull(asks.copy(changes = asks.changes + asks.changes).connects)
        assertNull(asks.copy(changes = listOf(asks.changes[0].copy(connect = null))).connects)
        assertEquals("x".repeat(40) + "…", ToolMarks.names(listOf("x".repeat(60))))
    }

    @Test
    fun aServerIsAddedForAProjectAndAnErrorKeepsTheForm() {
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(ProjectRow("site", "Site", false, null, null, null, null, null)))))
        var closed = false
        compose.setContent { AitvarasTheme(dark = false) { AddServer(session) { closed = true } } }
        compose.onNodeWithText("Add Server").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Name").performTextInput(" Tracker ")
        compose.onNodeWithContentDescription("Address, such as https://mcp.example.com/mcp").performTextInput("https://mcp.example.com/mcp")
        compose.onNodeWithText("Use in").performClick()
        compose.onNodeWithText("Site").performClick()
        phone.serverProblem = IllegalStateException("x")
        compose.onNodeWithText("Add Server").performClick()
        compose.waitForIdle()
        assertFalse(closed)
        assertNull("in the sheet, not in a dialog", session.lastError)
        phone.serverProblem = null
        compose.onNodeWithText("Add Server").performClick()
        compose.waitForIdle()
        assertTrue("${phone.servers} ${session.lastError}", closed)
        val added = phone.servers.single()
        assertEquals(listOf("Tracker", "https://mcp.example.com/mcp", McpServerKind.HTTP, false), listOf(added.name, added.target, added.kind, added.allProjects))
        assertEquals(listOf(Triple("Tracker", "site", true)), phone.switched)
    }

    @Test
    fun aNewProjectSetsOnlyWhatDiffersFromTheServersOwnChoice() {
        fun row(id: String, all: Boolean) = McpServerRow(id, id, McpServerKind.HTTP, "https://example.com", false, false, false, all, emptyList(), emptyList(), emptyList())
        phone.mcpServers.onPatches(listOf(McpServersPatch.Reset(listOf(row("all", true), row("none", false), row("same", true), row("untouched", true)))))
        val draft = ProjectDraft("server").also { it.name = "Site" }
        draft.servers = mapOf("all" to false, "none" to true, "same" to true)
        kotlinx.coroutines.runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Home server", true, DeviceLink.ONLINE, null, false, null, true)))))
        session.projectActions.create(draft)
        compose.waitUntil(5_000) { phone.switched.size >= 2 }
        assertEquals(listOf(Triple("all", "Site", false), Triple("none", "Site", true)), phone.switched)
    }

    private fun tracker(id: String = "t", tools: Int = 2) = McpServerRow(
        id, "tracker", McpServerKind.HTTP, "https://mcp.example.com/mcp", false, false, false, true, listOf(McpProjectSwitch("site", "Site", true), McpProjectSwitch("shop", "Shop", false)),
        listOf("Authorization"), (1..tools).map { McpToolRow("tool_$it", ToolMarkKind.CHANGE, false, "v$it") },
    )

    @Test
    fun aServersPageMarksSwitchesAndRemoves() {
        phone.mcpServers.onPatches(listOf(McpServersPatch.Reset(listOf(tracker(tools = 12)))))
        compose.setContent { AitvarasTheme(dark = false) { ServersPage(session) {} } }
        compose.onNodeWithText("On in Site", substring = true).performClick()
        compose.onNodeWithText("Authorization").assertIsDisplayed()
        compose.onNodeWithText("tool_9").assertDoesNotExist()
        compose.onNode(hasScrollToNodeAction()).performScrollToNode(hasText("Show all 12 tools"))
        compose.onNodeWithText("tool_2").performClick()
        compose.onNodeWithText("Asks, except in Full access").performClick()
        compose.waitForIdle()
        assertEquals(listOf(listOf("t", "tool_2", ToolMarkKind.CRITICAL, "v2")), phone.marked)
        compose.onNodeWithText("Shop").performClick()
        compose.waitForIdle()
        assertEquals(listOf(Triple("t", "shop", true)), phone.switched)
        compose.onNode(hasScrollToNodeAction()).performScrollToNode(hasText("Remove Server…"))
        compose.onNodeWithText("Remove Server…").performClick()
        assertTrue("asks first", phone.removed.isEmpty())
        compose.onNodeWithText("Remove").performClick()
        compose.waitForIdle()
        assertEquals(listOf("t"), phone.removed)
        compose.onNodeWithText("Add server…").assertIsDisplayed()
    }

    @Test
    fun anotherHostIsSaidBeforeAndOpensTheNewServer() {
        phone.mcpServers.onPatches(listOf(McpServersPatch.Reset(listOf(tracker()))))
        compose.setContent { AitvarasTheme(dark = false) { ServersPage(session) {} } }
        compose.onNodeWithText("tracker").performClick()
        compose.onNodeWithText("Edit…").performClick()
        compose.onNodeWithText("Save").assertIsNotEnabled()
        compose.onNodeWithText("On the same host", substring = true).assertIsDisplayed()
        compose.onNodeWithContentDescription("Address").performTextReplacement("https://mcp.example.net/mcp")
        compose.onNodeWithText("This is another host.", substring = true).assertIsDisplayed()
        phone.serverProblem = IllegalStateException("x")
        compose.onNodeWithText("Save").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Save").assertIsDisplayed()
        phone.serverProblem = null
        compose.onNodeWithText("Save").performClick()
        compose.waitForIdle()
        assertEquals(listOf("t" to "https://mcp.example.net/mcp"), phone.readdressed)
        // Gone until the core sends the new one: then its page opens.
        phone.mcpServers.onPatches(listOf(McpServersPatch.Reset(listOf(tracker("new")))))
        compose.onNodeWithText("Remove Server…").assertExists()
    }

    @Test
    fun onlyAnotherHostPortOrSchemeMovesAServer() {
        val old = "https://mcp.example.com/mcp"
        for (same in listOf(old, "https://mcp.example.com/v2", "https://MCP.example.com", "", "https://", "not an address")) assertFalse(same, ServerWords.moves(old, same))
        for (other in listOf("https://mcp.example.net/mcp", "https://mcp.example.com:8443/mcp", "http://mcp.example.com/mcp")) assertTrue(other, ServerWords.moves(old, other))
    }

    /** A phone keeps no key: it sends one to the device the user chooses, and names those it can reach. */
    @Test
    fun aNewKeyGoesToTheChosenDevice() {
        phone.mcpServers.onPatches(listOf(McpServersPatch.Reset(listOf(tracker()))))
        compose.setContent { AitvarasTheme(dark = false) { ServersPage(session) {} } }
        compose.onNodeWithText("tracker").performClick()
        compose.onNodeWithText("Replace…").assertDoesNotExist()
        kotlinx.coroutines.runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        val chosen = SilentRemote()
        phone.remotes["server"] = chosen
        fun row(id: String, link: DeviceLink = DeviceLink.ONLINE) = DeviceRow(id, "My $id", true, link, null, false, null, true)
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(row("laptop"), row("server"), row("away", DeviceLink.OFFLINE)))))
        compose.onNodeWithText("Replace…").performClick()
        compose.onNodeWithText("My away").assertDoesNotExist()
        compose.onNodeWithText("Replace").assertIsNotEnabled()
        compose.onNodeWithText("My server").performClick()
        compose.onNodeWithContentDescription("New value").performTextInput("example-key")
        compose.onNodeWithText("Replace").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Replace").assertIsDisplayed()
        chosen.takesKeys = true
        compose.onNodeWithText("Replace").performClick()
        compose.waitForIdle()
        assertTrue(phone.remote.keys.isEmpty())
        assertEquals(listOf(listOf("t", "Authorization", "example-key")), chosen.keys)
        compose.onNodeWithContentDescription("New value").assertDoesNotExist()
    }

    /** The same way for the first one, where nobody gave the server any. */
    @Test
    fun aFirstKeyGoesToTheChosenDevice() {
        val bare = tracker().copy(secretSettings = emptyList())
        phone.mcpServers.onPatches(listOf(McpServersPatch.Reset(listOf(bare))))
        compose.setContent { AitvarasTheme(dark = false) { ServersPage(session) {} } }
        compose.onNodeWithText("tracker").performClick()
        compose.onNodeWithText(ServerWords.NO_KEY).assertExists()
        compose.onNodeWithText("Add key…").assertDoesNotExist()
        kotlinx.coroutines.runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        val chosen = SilentRemote()
        phone.remotes["server"] = chosen
        fun row(id: String) = DeviceRow(id, "My $id", true, DeviceLink.ONLINE, null, false, null, true)
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(row("laptop"), row("server")))))
        compose.onNodeWithText("Add key…").performClick()
        compose.onNodeWithText("My server").performClick()
        compose.onNodeWithContentDescription("Key").performTextInput("example-key")
        compose.onNodeWithText("Add").performClick()
        compose.waitForIdle()
        // Refused: the sheet stays, with what was typed.
        compose.onNodeWithText("Add").assertIsDisplayed()
        chosen.takesKeys = true
        compose.onNodeWithText("Add").performClick()
        compose.waitForIdle()
        assertTrue(phone.remote.keys.isEmpty())
        assertEquals(listOf(listOf("t", "example-key")), chosen.keys)
        compose.onNodeWithContentDescription("Key").assertDoesNotExist()
        // It has one now, and no key goes to a server without encryption or one that only the phone has.
        for (server in listOf(tracker(), bare.copy(unencrypted = true), bare.copy(onlyHere = true), bare.copy(kind = McpServerKind.STDIO))) {
            phone.mcpServers.onPatches(listOf(McpServersPatch.Reset(listOf(server))))
            compose.onNodeWithText("Add key…").assertDoesNotExist()
        }
    }
}
