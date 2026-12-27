package app.aitvaras.android

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.chat.Proposal
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import uniffi.aitvaras_ffi.NoHandle
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_viewmodels.ProposalCredential
import uniffi.aitvaras_viewmodels.ProposalServerView
import uniffi.aitvaras_viewmodels.ProposalToolChoice
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.ToolMarkKind
import uniffi.aitvaras_viewmodels.ToolMarkView

/** mcp-servers.md, "A failed try": one plain reason, and a key only where one helps. */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class ServerReviewTest {
    @get:Rule
    val compose = createComposeRule()

    private class Remote : RemoteCore(NoHandle) {
        val entered = mutableListOf<List<String>>()
        var checks = 0
        val declined = mutableListOf<String>()

        /** A check that runs until the test ends it. */
        var running: CompletableDeferred<Unit>? = null

        override suspend fun declineProposalServer(proposal: String, server: String) {
            declined += "$proposal $server"
        }

        override suspend fun enterServerKey(proposal: String, server: String, keys: List<ProposalCredential>) {
            entered += keys.map { "${it.field}: ${it.value}" }
        }

        override suspend fun reviewProposalServer(proposal: String, server: String, picks: List<ProposalToolChoice>?) {
            checks++
            running?.await()
        }
    }

    private val remote = Remote()
    private var server by mutableStateOf(failed())

    private fun failed(problem: String? = null, keys: List<String> = emptyList(), otherKeys: List<String> = emptyList(), hasKey: Boolean = false) = ProposalServerView(
        "s", "Tracker", "failed", emptyList(), hosted = true, needsSignIn = false, keys = keys, otherKeys = otherKeys, hasKey = hasKey, problem = problem,
    )

    private fun show() {
        val context = RuntimeEnvironment.getApplication()
        val session = Session(SilentCore(), PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined))
        compose.setContent {
            AitvarasTheme(dark = false) { Proposal(session, remote, ProposalView("p", 1u, "approved", false, emptyList(), emptyList(), listOf(server))) }
        }
    }

    private fun enter(key: String) {
        compose.onNode(hasSetTextAction()).performTextInput(key)
        compose.onNodeWithText("Connect").performClick()
    }

    @Test
    fun aRefusedKeySaysSoAndIsAskedForAgain() {
        val refused = "The server didn't accept this key."
        server = failed(keys = listOf("Authorization"))
        show()
        compose.onAllNodesWithText(refused).assertCountEquals(0)
        enter("mistyped-key")
        for (key in listOf("example-key", "other-key")) {
            server = failed(refused, keys = listOf("Authorization"))
            compose.onAllNodesWithText(refused).assertCountEquals(1)
            compose.onNodeWithText("Connect").assertIsNotEnabled()
            compose.onAllNodesWithText("Try Again").assertCountEquals(0)
            enter(key)
        }
        assertEquals(listOf("mistyped-key", "example-key", "other-key").map { listOf("Authorization: $it") }, remote.entered)
    }

    @Test
    fun anyOtherFailureTriesTheSavedKeyAgainOrTakesAnother() {
        server = failed("The server didn't answer in time.", otherKeys = listOf("Authorization"), hasKey = true)
        show()
        compose.onNodeWithText("The server didn't answer in time.").assertIsDisplayed()
        compose.onNodeWithText("Try Again").performClick()
        assertEquals(1, remote.checks)
        assertTrue(remote.entered.isEmpty())
        compose.onNodeWithText("Use Another Key").performClick()
        enter("example-key")
        assertEquals(listOf(listOf("Authorization: example-key")), remote.entered)
        // It fails the same way: both ways are there again.
        compose.onNodeWithText("Try Again").assertIsDisplayed()
    }

    @Test
    fun aServerCanBeDeclinedUntilItIsConnected() {
        val steps = listOf(
            failed(keys = listOf("Authorization")),
            failed("The server didn't answer in time.", otherKeys = listOf("Authorization"), hasKey = true),
            failed().copy(needsSignIn = true),
            failed().copy(status = "waiting"),
            failed().copy(status = "ready", hosted = false, tools = listOf(ToolMarkView("look", ToolMarkKind.READ))),
        )
        show()
        for (step in steps) {
            server = step
            compose.onNodeWithText("Reject").performClick()
        }
        assertEquals(List(steps.size) { "p s" }, remote.declined)
        // Also while a check runs, when nothing else can be pressed.
        remote.running = CompletableDeferred()
        server = failed("The server didn't answer in time.")
        compose.onNodeWithText("Try Again").performClick()
        compose.onNodeWithText("Try Again").assertIsNotEnabled()
        compose.onNodeWithText("Reject").performClick()
        assertEquals(steps.size + 1, remote.declined.size)
        remote.running?.complete(Unit)
        server = failed().copy(status = "enabled")
        compose.onAllNodesWithText("Reject").assertCountEquals(0)
    }

    @Test
    fun manyToolsAreCountedAndFolded() {
        val tools = List(1000) { ToolMarkView("tool$it", if (it < 700) ToolMarkKind.READ else ToolMarkKind.CRITICAL) }
        server = failed().copy(status = "ready", hosted = false, tools = tools)
        show()
        compose.onNodeWithText("1000 tools: 700 Read, 300 Critical").assertIsDisplayed()
        compose.onAllNodesWithText("tool0").assertCountEquals(0)
        compose.onNodeWithText("Turn On Server").assertIsDisplayed()
        compose.onNodeWithText("Show all 1000 tools").performClick()
        compose.onNodeWithText("tool0").assertIsDisplayed()
        // Only what is in view is drawn.
        compose.onAllNodesWithText("tool500").assertCountEquals(0)
        compose.onNodeWithText("Show less").performClick()
        compose.onAllNodesWithText("tool0").assertCountEquals(0)
        // A few need no fold, and a connected server says how many it has.
        server = server.copy(tools = tools.take(8))
        compose.onNodeWithText("tool7").assertExists()
        server = server.copy(status = "enabled", hosted = true, tools = tools)
        compose.onNodeWithText("1000 tools: 700 Read, 300 Critical").assertIsDisplayed()
    }

    /** The sign-in's own state is on the device the chat runs on. */
    @Test
    fun aSignInThatCantStartSaysWhy() {
        val elsewhere = "Sign in with Aitvaras on the device the chat runs on: Settings, MCP servers."
        server = failed().copy(needsSignIn = true)
        show()
        compose.onNodeWithText(elsewhere).assertIsDisplayed()
        server = server.copy(problem = "The server's sign-in service didn't answer as expected.")
        compose.onNodeWithText("The server's sign-in service didn't answer as expected.").assertIsDisplayed()
        compose.onAllNodesWithText(elsewhere).assertCountEquals(0)
        compose.onNodeWithText("Try Again").performClick()
        assertEquals(1, remote.checks)
    }

    @Test
    fun aDeviceThatGivesNoReasonStillShowsTheFailure() {
        show()
        compose.onNodeWithText("Connection check failed.").assertIsDisplayed()
        compose.onNodeWithText("Try Again").performClick()
        assertEquals(1, remote.checks)
    }
}
