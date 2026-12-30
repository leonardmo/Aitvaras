package app.aitvaras.android

import app.aitvaras.android.session.AgentChoice
import app.aitvaras.android.session.ProjectDeletion
import app.aitvaras.android.session.ProjectDraft
import app.aitvaras.android.session.ProjectStart
import app.aitvaras.android.session.SignIns
import app.aitvaras.android.ui.chats.MoveWords
import app.aitvaras.android.ui.projects.ProjectWords
import app.aitvaras.android.ui.projects.FileWords
import app.aitvaras.android.ui.projects.SetupWords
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
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.ProjectMirrors
import uniffi.aitvaras_viewmodels.ProjectSetup
import uniffi.aitvaras_viewmodels.ProjectFile
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SetupState
import uniffi.aitvaras_viewmodels.SignInCli

@RunWith(RobolectricTestRunner::class)
class ProjectPagesTest {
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
    fun theSetupCommandIsReadAsItIs() {
        fun row(json: String, isDefault: Boolean) = listOf(
            SettingRow(ProjectStart.SETUP, "", "", SettingsPage.PROJECT, "", SettingScope.PROJECT, SettingSensitivity.SENSITIVE, SettingControl.Text(1000u), json, isDefault),
        )
        assertEquals("", ProjectStart.setup(emptyList()))
        assertEquals("", ProjectStart.setup(row("\"\"", isDefault = true)))
        assertEquals("npm ci && echo \"a\"", ProjectStart.setup(row("\"npm ci && echo \\\"a\\\"\"", isDefault = false)))
    }

    @Test
    fun copiesOnNoDeviceAreOff() {
        assertEquals(ProjectMirrors.Off, ProjectWords.toggled(listOf("a"), "a", false))
        assertEquals(ProjectMirrors.Selected(listOf("a", "b")), ProjectWords.toggled(listOf("a"), "b", true))
        assertEquals(ProjectMirrors.Selected(listOf("a")), ProjectWords.toggled(listOf("a"), "a", true))
    }

    @Test
    fun aRepositoryPreselectsGitUntilTheUserPicks() {
        val draft = ProjectDraft("server")
        assertEquals(mapOf<String, String?>("server" to null), draft.folders)
        assertEquals(ProjectStorage.LinkedFolder, draft.files)
        draft.setFolder("server", "/srv/repo", isGit = true)
        assertEquals(ProjectStorage.Git, draft.files)
        draft.setFolder("server", null, isGit = true)
        assertEquals("the default folder is a new one", ProjectStorage.LinkedFolder, draft.files)

        draft.storage = ProjectStorage.OneDevice("server")
        draft.runsOn = NewChatsRunOn.Device("server")
        draft.leaveOut("server")
        assertTrue(draft.folders.isEmpty())
        assertEquals(ProjectStorage.LinkedFolder, draft.files)
        assertEquals(NewChatsRunOn.ThisDevice, draft.runsOn)

        draft.storage = ProjectStorage.LinkedFolder
        draft.setFolder("server", "/srv/repo", isGit = true)
        assertEquals("what the user picked stays", ProjectStorage.LinkedFolder, draft.files)
    }

    @Test
    fun aProjectIsCreatedOnADeviceThatCanBeReached() {
        val draft = ProjectDraft("server")
        draft.setFolder("mac", null, isGit = false)
        assertEquals("server", draft.first(listOf("server", "mac"), listOf("server", "mac")))
        assertEquals("mac", draft.first(listOf("server", "mac"), listOf("mac")))
        assertEquals("server", draft.first(listOf("server", "mac"), emptyList()))
        draft.leaveOut("server")
        draft.leaveOut("mac")
        assertNull(draft.first(listOf("server", "mac"), listOf("server", "mac")))
    }

    @Test
    fun aFolderSaysHowItStandsAndWhatHelps() {
        val empty = ProjectSetup(SetupState.FOLDER_EMPTY, "The code isn't here.")
        assertEquals("Folder empty. The code isn't here.", SetupWords.line(empty, git = true))
        assertEquals("Get the Code", SetupWords.again(empty.state, git = true))
        assertEquals("Check Again", SetupWords.again(empty.state, git = false))
        assertEquals("Downloading", SetupWords.line(ProjectSetup(SetupState.DOWNLOADING, ""), git = true))
        assertEquals("Ready", SetupWords.line(ProjectSetup(SetupState.READY, ""), git = true))
        assertNull(SetupWords.line(ProjectSetup(SetupState.READY, ""), git = false))
        for (state in listOf(SetupState.NEEDS_SIGN_IN, SetupState.WAITING_FOR_DEVICE, SetupState.FAILED)) assertEquals("Try Again", SetupWords.again(state, git = true))
        for (state in listOf(SetupState.READY, SetupState.DOWNLOADING, SetupState.OTHER_FILES, SetupState.INSIDE_REPOSITORY)) assertNull(SetupWords.again(state, git = true))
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

    @Test
    fun theOneDeviceAProjectLivesOnOffersToCopyItsFiles() {
        assertEquals("Copy Files", SetupWords.again(SetupState.FOLDER_EMPTY, git = false, copies = true))
        assertEquals("Check Again", SetupWords.again(SetupState.FOLDER_EMPTY, git = false))
        assertEquals("Try Again", SetupWords.again(SetupState.WAITING_FOR_DEVICE, git = false, copies = true))
        assertNull(SetupWords.again(SetupState.DOWNLOADING, git = false, copies = true))
    }

    @Test
    fun theWayUpEndsAtTheProjectsFolder() {
        assertNull(FileWords.above(""))
        assertEquals("", FileWords.above("docs"))
        assertEquals("docs", FileWords.above("docs/plans"))
    }

    @Test
    fun aFileSaysItsSizeAndDateAndAFolderNeither() {
        val file = ProjectFile("Plan.md", "docs/Plan.md", false, 1536uL, 0uL)
        assertEquals("1.5 KB, then", FileWords.detail(file) { "then" })
        assertEquals("", FileWords.detail(ProjectFile("docs", "docs", true, 0uL, 0uL)))
        assertEquals("12 bytes", FileWords.size(12uL))
        assertEquals("400 MB", FileWords.size(400_000_000uL))
        assertEquals("*/*", FileWords.type("Makefile"))
        assertEquals("image/png", FileWords.type("logo.png"))
    }
}
