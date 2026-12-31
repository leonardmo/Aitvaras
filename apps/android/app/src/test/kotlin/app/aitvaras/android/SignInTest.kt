package app.aitvaras.android

import androidx.compose.foundation.layout.Column
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.AccountSignIn
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SignInProblem
import app.aitvaras.android.session.SignInSpot
import app.aitvaras.android.session.SignIns
import app.aitvaras.android.session.site
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.settings.AgentRows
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
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.CliRow
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.LoginRow
import uniffi.aitvaras_viewmodels.LoginStage
import uniffi.aitvaras_viewmodels.SignInCli
import uniffi.aitvaras_viewmodels.SignInState

/** Signing in an agent: all of it in the account's own row (devices-and-sign-in.md, "Signing in an agent"; #524). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1400dp-xhdpi")
class SignInTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })
    private val spot = SignInSpot(SignInCli.CLAUDE_CODE, "claude")

    init {
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Home server", true, DeviceLink.ONLINE, null, false, null, true)))))
    }

    private fun login(stage: LoginStage, id: String = "l", account: String? = null, message: String? = null) = LoginRow(
        id, SignInCli.CLAUDE_CODE, account, "Claude Code", stage, "https://claude.example/login", "claude.example", "https://console.example/code", null, false, true, null, message, 0uL,
    )

    private fun account(state: SignInState, problem: String? = null, models: String? = null) =
        AgentAccount("claude", ChatAgent.CLAUDE_CODE, "Claude Code", "", state, problem, null, emptyList(), models)

    private fun says(state: SignInState, vararg logins: LoginRow) = phone.remote.details!!.onPatches(listOf(DevicePatch.Reset(DeviceDetails(
        "Home server", "1", DeviceUpdate.UpToDate, emptyList(), listOf(CliRow(SignInCli.CLAUDE_CODE, "Claude Code", state, null)), logins.toList(),
        accounts = listOf(account(state)),
    ))))

    private fun page() = compose.setContent { AitvarasTheme(dark = false) { Column { AgentRows(session, session.devices.single()) } } }

    @Test
    fun onlyTheLastFailureSpeaks() {
        fun of(vararg logins: LoginRow, state: SignInState = SignInState.SIGNED_OUT, unchecked: String? = null, unlisted: String? = null, problem: SignInProblem? = null) =
            AccountSignIn.of(spot, state, unchecked, unlisted, logins.toList(), problem)
        assertEquals("No.", of(login(LoginStage.FAILED, message = "No.")).problem)
        assertEquals("The sign-in took too long. Start it again.", of(login(LoginStage.EXPIRED)).problem)
        for (quiet in listOf(LoginStage.CANCELLED, LoginStage.SIGNED_IN)) assertEquals(AccountSignIn(), of(login(LoginStage.FAILED, "1"), login(quiet, "2")))
        assertNull("signed in since", of(login(LoginStage.FAILED), state = SignInState.SIGNED_IN).problem)
        assertEquals("another account's", AccountSignIn(), of(login(LoginStage.WAITING, account = "work")))
        assertEquals("2", of(login(LoginStage.FAILED, "1"), login(LoginStage.WAITING, "2")).login?.id)
        // The device couldn't tell, or has no models: asked again, no new sign-in.
        assertEquals(AccountSignIn(problem = "No answer.", checksAgain = true), of(state = SignInState.UNKNOWN, unchecked = "No answer."))
        assertEquals(AccountSignIn(problem = "No models.", checksAgain = true), of(state = SignInState.SIGNED_IN, unlisted = "No models."))
        assertEquals(AccountSignIn(), of(unlisted = "No models."))
        // A start that failed is news only until a newer sign-in is there.
        val refused = SignInProblem("Couldn't reach it.", after = "1")
        assertEquals("Couldn't reach it.", of(login(LoginStage.CANCELLED, "1"), problem = refused).problem)
        assertNull(of(login(LoginStage.CANCELLED, "1"), login(LoginStage.CANCELLED, "2"), problem = refused).problem)
        // A refused code has nothing to say once its sign-in ended.
        assertEquals("Refused.", of(login(LoginStage.WAITING), problem = SignInProblem("Refused.", login = "l")).problem)
        assertNull(of(login(LoginStage.CANCELLED), problem = SignInProblem("Refused.", login = "l")).problem)
    }

    @Test
    fun theFirstAccountGoesByTheAgentsNameOrNone() {
        assertTrue(spot.isSigned(login(LoginStage.WAITING)))
        assertTrue(spot.isSigned(login(LoginStage.WAITING, account = "claude")))
        assertFalse(spot.isSigned(login(LoginStage.WAITING, account = "work")))
        assertFalse(SignInSpot(SignInCli.CODEX, "codex").isSigned(login(LoginStage.WAITING)))
        assertEquals(spot, SignInSpot(SignInCli.CLAUDE_CODE, null))
    }

    @Test
    fun onlyWebPagesOpenForASignIn() {
        assertTrue(SignIns.isWebLink("https://example.com/login"))
        for (link in listOf("http://example.com", "intent://x#Intent;end", "file:///data", "javascript:alert(1)", "tel:1", "")) assertFalse(link, SignIns.isWebLink(link))
    }

    /** The other device sends the links: the buttons open a web page and nothing else. */
    @Test
    fun theButtonsNeverOpenAnotherAppsLink() {
        page()
        fun tap(link: String): String? {
            says(SignInState.SIGNED_OUT, login(LoginStage.WAITING, id = link).copy(link = link, fallbackLink = link))
            compose.onNodeWithText("Open in Browser").performClick()
            compose.waitForIdle()
            val browser = shadowOf(app).nextStartedActivity?.dataString
            compose.onNodeWithText("Use a Code Instead").performClick()
            compose.onNodeWithText("Open Page").performClick()
            compose.waitForIdle()
            assertEquals(browser, shadowOf(app).nextStartedActivity?.dataString)
            compose.onNodeWithText("Use the Browser Instead").performClick()
            return browser
        }
        assertEquals("https://claude.example/x", tap("https://claude.example/x"))
        for (link in listOf("intent://x#Intent;end", "http://claude.example", "file:///data")) assertNull(link, tap(link))
    }

    @Test
    fun aFailedSignInOffersTryAgainInItsRow() {
        page()
        says(SignInState.SIGNED_OUT, login(LoginStage.FAILED, "1", message = "The site refused."), login(LoginStage.FAILED, "2", message = "The window closed."))
        compose.onNodeWithText("The window closed.").assertExists()
        compose.onNodeWithText("The site refused.").assertDoesNotExist()
        phone.remote.loginProblem = Exception("x")
        compose.onNodeWithText("Try Again").performClick()
        compose.waitForIdle()
        assertEquals(listOf<Pair<SignInCli, String?>>(SignInCli.CLAUDE_CODE to "claude"), phone.remote.logins)
        assertNull("in the row, not in a dialog", session.lastError)
        compose.onNodeWithText("The window closed.").assertDoesNotExist()
        compose.onNodeWithText("Try Again").assertExists()
        // Signed in after all: a plain row again.
        says(SignInState.SIGNED_IN, login(LoginStage.FAILED), login(LoginStage.SIGNED_IN, "2"))
        compose.onNodeWithText("Signed in").assertExists()
        compose.onNodeWithText("Try Again").assertDoesNotExist()
    }

    @Test
    fun theCodeRouteNamesTheSiteItsButtonOpens() {
        page()
        says(SignInState.SIGNED_OUT, login(LoginStage.WAITING))
        compose.onNodeWithText("Signing in…").assertExists()
        compose.onNodeWithText("claude.example").assertExists()
        compose.onNodeWithText("Use a Code Instead").performClick()
        compose.onNodeWithText("console.example").assertExists()
        compose.onNodeWithText("claude.example").assertDoesNotExist()
        compose.onNode(hasSetTextAction()).performTextInput(" abc ")
        compose.onNodeWithText("Continue").performClick()
        compose.waitForIdle()
        assertEquals(listOf("abc"), phone.remote.codes)
        compose.onAllNodes(hasText("abc", substring = true)).assertCountEquals(0)
        compose.onNodeWithText("Cancel").performClick()
        compose.waitForIdle()
        assertEquals(listOf("l"), phone.remote.cancelled)
        assertNull(login(LoginStage.WAITING).copy(link = null).site(forCode = false))
    }

    /** The approval stands in the row too, and a sign-in asked for elsewhere can only be cancelled here. */
    @Test
    fun theApprovalStandsInTheRow() {
        page()
        phone.remote.approvals!!.onPatches(listOf(ApprovalsPatch.Reset(listOf(ApprovalCardView(
            id = "card", title = "Sign in an agent", summary = "Sign in Claude Code", detail = "", projectName = null, canAllowForProject = false,
            conversation = false, createdMs = 0uL, chat = null,
        )))))
        says(SignInState.SIGNED_OUT, login(LoginStage.APPROVAL, "elsewhere"))
        compose.onNodeWithText("Waiting for approval on Home server.").assertExists()
        compose.onNodeWithText("Allow once").assertDoesNotExist()
        says(SignInState.SIGNED_OUT)
        compose.onNodeWithText("Sign In…").performClick()
        compose.waitForIdle()
        says(SignInState.SIGNED_OUT, login(LoginStage.APPROVAL, "new"))
        compose.onNodeWithText("Allow once").assertExists()
    }

    /** Taps while the device still answers: one sign-in per account, and another account isn't held up. */
    @Test
    fun oneSignInPerAccountAtATime() {
        val signIns = session.devices.single().signIns(session)
        val work = SignInSpot(SignInCli.CLAUDE_CODE, "work")
        phone.remote.loginWait = kotlinx.coroutines.CompletableDeferred()
        repeat(3) { signIns.start(spot, "claude") }
        assertTrue(signIns.isStarting(spot))
        assertFalse(signIns.isStarting(work))
        signIns.start(work, "work")
        assertEquals(listOf<String?>("claude", "work"), phone.remote.logins.map { it.second })
        phone.remote.loginWait!!.complete(Unit)
        assertFalse(signIns.isStarting(spot))
        signIns.start(spot, "claude")
        assertEquals(3, phone.remote.logins.size)
    }

    @Test
    fun anAddedAgentSignsInRightAway() = runBlocking {
        says(SignInState.UNKNOWN)
        val device = session.devices.single()
        phone.remote.details!!.onPatches(listOf(DevicePatch.Reset(device.details!!.copy(accounts = emptyList()))))
        device.signIns(session).add(ChatAgent.CLAUDE_CODE, "")
        assertEquals("not before its state is known", 0, phone.remote.logins.size)
        says(SignInState.SIGNED_OUT)
        kotlinx.coroutines.withTimeout(5_000) { while (phone.remote.logins.isEmpty()) kotlinx.coroutines.delay(20) }
        assertEquals(listOf<Pair<SignInCli, String?>>(SignInCli.CLAUDE_CODE to "claude"), phone.remote.logins)
    }
}
