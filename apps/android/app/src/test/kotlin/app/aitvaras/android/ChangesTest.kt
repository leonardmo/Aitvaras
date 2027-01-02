package app.aitvaras.android

import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Changes
import app.aitvaras.android.session.DiffRow
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.chat.ChangesPage
import app.aitvaras.android.ui.chat.ChatScreen
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChangedFileRow
import uniffi.aitvaras_viewmodels.ChangesView
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatWorktree
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.FileChangeKind
import uniffi.aitvaras_viewmodels.ForgeName
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.ProjectsPatch

/** The Changes page of a chat on another device (changes-and-worktrees.md, "On the phone"). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h900dp-xhdpi")
class ChangesTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val server = phone.remote
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })

    init {
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        online(true)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project("site", ProjectStorage.Git), project("notes", ProjectStorage.LinkedFolder)))))
        chats(null)
    }

    private fun online(on: Boolean) = phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(
        DeviceRow("server", "Home server", false, if (on) DeviceLink.ONLINE else DeviceLink.OFFLINE, null, false, null, true),
    ))))

    private fun project(id: String, storage: ProjectStorage) = ProjectRow(id, id, false, null, null, storage, null, null)

    private fun chats(worktree: ChatWorktree?, state: ChatState = ChatState.SEEN) = server.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf("site", "notes").map {
        ChatSummary(
            id = "in $it", projectId = it, title = "Chat in $it", glyph = "chat", archived = false, agentTitle = "", state = state, unseen = false, updatedMs = 0uL,
            mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = worktree,
        )
    })))

    private fun view(vararg files: String, ahead: UInt = 0u, upstream: String? = "origin/fix-login", forge: ForgeName? = null, more: UInt = 0u, conflict: Boolean = false, refusal: String? = null) = ChangesView(
        "/site", true, "fix-login", upstream, ahead, 0u, files.map { ChangedFileRow(it, if (conflict) FileChangeKind.CONFLICTED else FileChangeKind.MODIFIED, null, false) },
        null, refusal, forge, more,
    )

    private fun card(id: String, chat: String) = ApprovalCardView(
        id = id, title = "Card $id", summary = "Push fix-login", detail = "", projectName = null, canAllowForProject = false, conversation = false, createdMs = 0uL, chat = chat,
    )

    private fun cards(vararg cards: ApprovalCardView) = server.approvals!!.onPatches(listOf(ApprovalsPatch.Reset(cards.toList())))

    private fun open(): Changes {
        session.openChat("in site")
        session.openChanges(session.chat!!)
        val changes = session.changes!!
        compose.setContent { AitvarasTheme(dark = false) { ChangesPage(session, changes) {} } }
        compose.waitForIdle()
        return changes
    }

    private fun shows(text: String) = compose.onNodeWithText(text, substring = true).assertExists()

    @Test
    fun aDiffIsNumberedPerSide() {
        val rows = DiffRow.parse("diff --git a/n b/n\n--- a/n\n+++ b/n\n@@ -3,4 +3,5 @@ Title\n keep\n-old\n+new\n+more\n tail\n\\ No newline at end of file\n")
        assertEquals(listOf(null to null, 3 to 3, 4 to null, null to 4, null to 5, 5 to 6), rows.map { it.old to it.new })
        assertEquals(listOf("", "", "−", "+", "+", ""), rows.map { it.sign })
        assertEquals(emptyList<DiffRow>(), DiffRow.parse("Binary files a/x.png and b/x.png differ"))
        assertEquals("a cut diff says so", "… (diff cut at 512 KB)", DiffRow.parse("@@ -1 +1 @@\n+a\n… (diff cut at 512 KB)\n").last().text)
        assertEquals("a broken header counts from 1", listOf(null, 1), DiffRow.parse("@@ broken @@\n+x").map { it.new })
    }

    @Test
    fun theChipIsInGitProjectsOnly() {
        session.openChat("in notes")
        assertFalse(session.hasChanges(session.chat!!))
        session.openChat("in site")
        compose.setContent { AitvarasTheme(dark = false) { ChatScreen(session, session.chat!!) } }
        shows("Changes")
        chats(ChatWorktree("/wt", "fix-login", false))
        compose.onNodeWithText("fix-login").performClick()
        assertEquals("in site", session.changes?.chat)
        chats(ChatWorktree("/wt", "fix-login", true))
        shows("Worktree is gone")
        session.closeChat()
        assertNull("it goes with its chat", session.changes)
    }

    @Test
    fun aFileIsReadAndEverythingCommitted() {
        server.changes = view("src/login.kt", "README.md", more = 2u)
        val changes = open()
        shows("4 files in fix-login")
        shows("And 2 more")
        compose.onNodeWithContentDescription("Modified: src/login.kt").performClick()
        shows("new src/login.kt")
        compose.onNodeWithContentDescription("Back").performClick()
        assertNull(changes.file)

        compose.onNodeWithText("Commit").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Commit message").performTextInput(" Fix login ")
        compose.onNodeWithText("Commit").assertIsEnabled().performClick()
        shows("Working…")
        server.changes = view(ahead = 1u)
        server.gitDone.complete("0123456789")
        compose.waitForIdle()
        assertEquals(listOf("commit Fix login []"), server.git)
        shows("Committed 0123456.")
        shows("fix-login is 1 commit ahead of origin.")
        assertEquals("", changes.message)
    }

    @Test
    fun aPushWaitsForItsOwnCard() {
        server.changes = view(ahead = 2u)
        cards(card("old", "in site"))
        open()
        compose.onNodeWithText("Push…").performClick()
        shows("Push waits for your answer…")
        cards(card("old", "in site"), card("other", "in notes"), card("own", "in site"))
        compose.waitForIdle()
        shows("Card own")
        compose.onNodeWithText("Card old").assertDoesNotExist()
        compose.onNodeWithText("Card other").assertDoesNotExist()
        cards(card("old", "in site"))
        compose.waitForIdle()
        shows("Working…")
        server.gitDone.completeExceptionally(CoreException.Invalid("The user said no."))
        compose.waitForIdle()
        shows("The user said no.")
        compose.onNodeWithText("Push…").assertIsEnabled()
    }

    @Test
    fun discardAsksFirst() {
        server.changes = view("README.md")
        open()
        compose.onNodeWithText("Discard…").performClick()
        shows("Discard 1 file? Their changes are lost.")
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(emptyList<String>(), server.git)
        compose.onNodeWithText("Discard…").performClick()
        compose.onNodeWithText("Discard").performClick()
        compose.waitForIdle()
        assertEquals(listOf("discard [README.md]"), server.git)
        server.changes = view()
        server.gitDone.complete("")
        compose.waitForIdle()
        shows("Discarded 1 file.")
        shows("No changes")
    }

    @Test
    fun aPullRequestIsCheckedFirst() {
        server.changes = view(forge = ForgeName.GIT_HUB)
        open()
        compose.onNodeWithText("Create Pull Request…").performClick()
        shows("From fix-login")
        compose.onNodeWithContentDescription("Title").performTextInput("2 ")
        compose.onNodeWithText("Create…").performClick()
        server.gitDone.complete("https://git.example.org/1")
        compose.waitForIdle()
        assertEquals(1, server.git.size)
        assertTrue(server.git.single(), server.git.single().endsWith("into main"))
        shows("Open in Browser")
    }

    @Test
    fun onlyAWebAddressIsOpened() {
        server.changes = view(forge = ForgeName.GIT_HUB)
        open()
        compose.onNodeWithText("Create Pull Request…").performClick()
        compose.onNodeWithText("Create…").performClick()
        server.gitDone.complete("intent://scan/#Intent;end")
        compose.waitForIdle()
        shows("Opened the pull request.")
        compose.onNodeWithText("Open in Browser").assertDoesNotExist()
    }

    @Test
    fun whatCannotBeDoneIsOffAndSaysWhy() {
        server.changes = view("a.kt", conflict = true)
        val changes = open()
        changes.message = "x"
        compose.waitForIdle()
        shows("Some files have conflicts.")
        compose.onNodeWithText("Commit").assertIsNotEnabled()
        compose.onNodeWithText("Discard…").assertIsNotEnabled()
        server.changes = view(ahead = 1u, refusal = "Push is off: this is the default branch.")
        compose.onNodeWithText("Refresh").performClick()
        shows("Push is off")
        compose.onNodeWithText("Push…").assertIsNotEnabled()
        chats(ChatWorktree("/wt", "fix-login", true))
        server.recreateFails = CoreException.Invalid("The branch is checked out elsewhere.")
        compose.onNodeWithText("Recreate from Branch").performClick()
        compose.waitForIdle()
        shows("The branch is checked out elsewhere.")
        compose.onNodeWithText("Push…").assertDoesNotExist()
        compose.waitForIdle()
        assertEquals(listOf("recreate"), server.git)
    }

    /** Offline, an older version or not allowed: its words, and another try. */
    @Test
    fun aDeviceThatCannotAnswerSaysWhy() {
        server.gitProblem = CoreException.Unreachable("Home server needs an update for this.")
        open()
        shows("Can't show the changes")
        shows("Home server needs an update for this.")
        compose.onNodeWithText("Commit").assertDoesNotExist()
        server.gitProblem = null
        server.changes = view("README.md")
        compose.onNodeWithText("Try Again").performClick()
        shows("1 file in fix-login")
        compose.onNodeWithText("needs an update", substring = true).assertDoesNotExist()
    }

    /** The chat is opened anew when its device comes back; what was started isn't forgotten. */
    @Test
    fun aPushIsStillThereAfterTheConnectionWasLost() {
        server.changes = view(ahead = 1u)
        val changes = open()
        changes.push()
        online(false)
        online(true)
        session.openChanges(session.chat!!)
        assertSame(changes, session.changes)
        server.gitDone.complete("fix-login")
        compose.waitForIdle()
        shows("Pushed fix-login.")
    }

    /** Away for long: that it may still happen stays, and only what reading said goes once the device is back. */
    @Test
    fun whatMayStillBeDoneStays() {
        server.changes = view(ahead = 1u)
        val changes = open()
        changes.push()
        server.gitProblem = CoreException.Unreachable("Home server is offline.")
        server.gitDone.completeExceptionally(CoreException.Unreachable("Home server is offline. It may still be done there."))
        compose.waitForIdle()
        shows("It may still be done there.")
        server.gitProblem = null
        changes.refresh()
        compose.waitForIdle()
        shows("It may still be done there.")
        changes.acceptGitState()
        compose.waitForIdle()
        compose.onNodeWithText("may still be done", substring = true).assertDoesNotExist()
        server.gitProblem = CoreException.Unreachable("Home server is offline.")
        changes.refresh()
        compose.waitForIdle()
        shows("Home server is offline.")
        server.gitProblem = null
        changes.refresh()
        compose.waitForIdle()
        compose.onNodeWithText("is offline", substring = true).assertDoesNotExist()
    }
}
