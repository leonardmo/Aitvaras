package app.aitvaras.android

import app.aitvaras.android.session.AgentChoice
import app.aitvaras.android.session.ProjectDeletion
import app.aitvaras.android.session.ProjectDraft
import app.aitvaras.android.session.ProjectStart
import app.aitvaras.android.session.SignIns
import app.aitvaras.android.ui.chats.MoveWords
import app.aitvaras.android.ui.projects.ProjectWords
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.FolderDifferences
import uniffi.aitvaras_viewmodels.LoginRow
import uniffi.aitvaras_viewmodels.LoginStage
import uniffi.aitvaras_viewmodels.MovePreview
import uniffi.aitvaras_viewmodels.ProjectMirrors
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.SignInCli

@RunWith(RobolectricTestRunner::class)
class ProjectPagesTest {
    @Test
    fun aNewProjectNeedsANameAndAFolder() {
        val draft = ProjectDraft()
        draft.name = "  "
        assertEquals("Give it a name first.", draft.missing)
        draft.name = "Notes"
        assertEquals("It needs a folder on at least one device.", draft.missing)
        // Null is the default folder there, and counts.
        draft.folders["server"] = null
        assertNull(draft.missing)
    }

    @Test
    fun fullAccessIsNeverAProjectsDefault() {
        assertNull(ProjectStart.mode(ChatMode.FULL_ACCESS))
        assertEquals(ProjectStart.MODE to "\"ask\"", ProjectStart.mode(ChatMode.ASK))
        assertEquals(ProjectStart.MODE to null, ProjectStart.mode(null as ChatMode?))
    }

    @Test
    fun theAgentGoesWithItsModelAndEffort() {
        assertEquals(
            listOf(ProjectStart.AGENT to "\"codex\"", ProjectStart.MODEL to "\"a \\\"b\\\"\"", ProjectStart.EFFORT to "\"\""),
            ProjectStart.agent(AgentChoice(ChatAgent.CODEX, "a \"b\"")),
        )
        assertTrue(ProjectStart.agent(null as AgentChoice?).all { it.second == null })
    }

    @Test
    fun copiesOnNoDeviceAreOff() {
        assertEquals(ProjectMirrors.Off, ProjectWords.toggled(listOf("a"), "a", false))
        assertEquals(ProjectMirrors.Selected(listOf("a", "b")), ProjectWords.toggled(listOf("a"), "b", true))
        assertEquals(ProjectMirrors.Selected(listOf("a")), ProjectWords.toggled(listOf("a"), "a", true))
    }

    @Test
    fun aMoveSaysWhatDiffers() {
        assertEquals("1 file differs, 3 are missing on Server, 2 only there", MoveWords.differences(FolderDifferences(1u, 3u, 2u, emptyList()), "Server"))
        assertTrue(MoveWords.same(FolderDifferences(0u, 0u, 0u, emptyList())))
        assertEquals(
            "The branch and uncommitted changes move along; ignored files stay. It works in /srv/x there. It moves when the running turn ends.",
            MoveWords.summary(MovePreview(null, true, ProjectStorage.Git, "/srv/x", null, null), "Server"),
        )
    }

    @Test
    fun deletingSaysHowManyMemoriesGo() {
        assertEquals("No memories will move to Trash.", ProjectDeletion("c", "x", 0u).memoryMessage)
        assertEquals("1 memory will move to Trash.", ProjectDeletion("c", "x", 1u).memoryMessage)
    }

    @Test
    fun onlyWebPagesOpenForASignIn() {
        assertTrue(SignIns.isWebLink("https://example.com/login"))
        for (link in listOf("http://example.com", "intent://x#Intent;end", "file:///data", "javascript:alert(1)", "tel:1", "")) assertFalse(link, SignIns.isWebLink(link))
    }

    @Test
    fun oneSignInPerAccountAtATime() {
        fun login(account: String?, stage: LoginStage) =
            LoginRow("l", SignInCli.CLAUDE_CODE, account, "Claude", stage, null, null, null, null, false, false, null, null, 0uL)
        val first = listOf(login(null, LoginStage.WAITING))
        assertTrue(SignIns.busy(first, SignInCli.CLAUDE_CODE, "claude"))
        assertFalse(SignIns.busy(first, SignInCli.CLAUDE_CODE, "work"))
        assertFalse(SignIns.busy(first, SignInCli.CODEX, "codex"))
        assertFalse(SignIns.busy(listOf(login(null, LoginStage.EXPIRED)), SignInCli.CLAUDE_CODE, "claude"))
    }
}
