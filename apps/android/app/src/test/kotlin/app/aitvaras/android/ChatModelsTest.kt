package app.aitvaras.android

import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import uniffi.aitvaras_viewmodels.WorkerState
import uniffi.aitvaras_viewmodels.WorkerEdit
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.WorkerCard
import app.aitvaras.android.ui.chat.WorkerStart
import app.aitvaras.android.ui.chat.DecisionCards
import android.content.Context
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.ChatModels
import app.aitvaras.android.session.ContextSizes
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.UsageReading
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.DockFace
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.sendOf
import app.aitvaras.android.ui.chat.AccountChoice
import app.aitvaras.android.ui.chat.ModelChip
import app.aitvaras.android.ui.chat.RunSettings
import app.aitvaras.android.ui.chat.SettingsBody
import app.aitvaras.android.ui.chat.modelHint
import app.aitvaras.android.ui.chat.runSettings
import java.io.File
import java.time.Instant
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
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.ContextGauge
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.LocalModelState
import uniffi.aitvaras_viewmodels.NewChatDefaultsView
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.SignInState
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.UsageLimitView

/** What a chat runs on, and what the picker says about each choice (composer.md, "Pickers"; #534). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1600dp-xhdpi")
class ChatModelsTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val opus = ChatModel("opus-6", "Opus 6", "Best at hard work", emptyList(), null, true, false, kind = "opus")
    private val haiku = ChatModel("haiku-5", "Haiku 5", "", emptyList(), null, false, false)

    private fun account(id: String, agent: ChatAgent, state: SignInState = SignInState.SIGNED_IN, models: List<ChatModel> = listOf(opus, haiku)) =
        AgentAccount(id, agent, if (agent == ChatAgent.CODEX) "Codex" else "Claude Code", "", state, null, null, models, null)

    private val claude = account("claude", ChatAgent.CLAUDE_CODE)

    private fun details(vararg accounts: AgentAccount) =
        DeviceDetails("Mac", "1", DeviceUpdate.UpToDate, emptyList(), emptyList(), emptyList(), accounts = accounts.toList(), mayUse = true)

    private fun says(details: DeviceDetails) = phone.remote.details!!.onPatches(listOf(DevicePatch.Reset(details)))

    private fun row(model: String, account: String? = null) = ChatSummary(
        id = "c", projectId = "general", title = "Chat", glyph = "chat", archived = false, agentTitle = "", state = ChatState.SEEN, unseen = false, updatedMs = 1uL,
        mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
    ).copy(agent = ChatAgent.CLAUDE_CODE, model = model, account = account)

    private fun link(link: DeviceLink) = phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "Mac", true, link, null, false, null, true)))))

    private fun session(model: String = "opus-6", account: String? = null): Session {
        val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })
        runBlocking { session.connect(NoKeys, File("peers"), "Phone", "0") }
        link(DeviceLink.ONLINE)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(ProjectRow("general", "General", true, null, null, null, null, null)))))
        phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(row(model, account)))))
        says(details(claude))
        return session
    }

    /** As [runSettings] makes them for a chat, without the core's functions, which the JVM doesn't have. */
    private fun settings(model: String, account: String = "claude", pending: Boolean = false): RunSettings {
        val phone = SilentRemote()
        val device = PairedDevice(phone, DeviceRow("mac", "Mac", true, DeviceLink.ONLINE, null, false, null, true), CoroutineScope(Dispatchers.Unconfined)) { _, _ -> }
        phone.details!!.onPatches(listOf(DevicePatch.Reset(details(claude))))
        return RunSettings(
            device, listOf(device), ChatAgent.CLAUDE_CODE, model, "", ChatMode.ASK, {}, {}, {}, {}, {},
            accounts = AccountChoice(listOf(claude), account, running = account), pending = pending,
        )
    }

    @Test
    fun aModelIsRetiredOnlyWhereItsListSaysSo() {
        val models = listOf(opus, haiku)
        assertTrue(ChatModels.isRetired("opus-5", models))
        for (there in listOf("opus-6", "opus", "")) assertFalse(there, ChatModels.isRetired(there, models))
        assertFalse("nobody knows without a list", ChatModels.isRetired("opus-5", emptyList()))
    }

    @Test
    fun aRetiredModelHoldsSendUntilAnotherIsPicked() {
        val session = session("opus-5")
        session.open(session.devices.single(), "c")
        val chat = session.chat!!
        assertTrue(chat.lacksModel)
        compose.setContent { AitvarasTheme(dark = false) { ModelChip(settings("opus-5")) {} } }
        compose.onNodeWithContentDescription("Claude Code, opus-5 is retired, Send waits until you pick another").assertExists()
        chat.draft = "Go on"
        chat.send()
        assertEquals("nothing is lost", "Go on", chat.draft)
        assertFalse(chat.sending)
        // Away, the message says so itself; no other can be picked then.
        compose.runOnIdle { link(DeviceLink.OFFLINE) }
        assertFalse(ChatModels.holdsSend(session.devices.single(), chat.summary))
        compose.runOnIdle {
            link(DeviceLink.ONLINE)
            phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(row("haiku-5")))))
        }
        assertFalse(ChatModels.holdsSend(session.devices.single(), row("haiku-5")))
    }

    @Test
    fun aRemovedAccountAsksForAnAgent() {
        val session = session(account = "claude@work")
        session.open(session.devices.single(), "c")
        assertTrue(session.chat!!.lacksModel)
        compose.setContent { AitvarasTheme(dark = false) { ModelChip(settings("opus-6", "claude@work")) {} } }
        compose.onNodeWithText("Pick an agent", useUnmergedTree = true).assertExists()
        // A device that names no accounts hasn't removed one.
        assertFalse(ChatModels.accountGone(ChatAgent.CLAUDE_CODE, "claude@work", emptyList()))
        assertFalse(ChatModels.accountGone(ChatAgent.PI, null, listOf(claude)))
    }

    /** No model goes along with a new chat unless one is picked, so none is named. */
    @Test
    fun aNewChatLeavesTheModelToItsDevice() {
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.ASK)
        val session = session()
        session.startNewChat("general")
        val chat = session.newChat!!
        compose.setContent {
            AitvarasTheme(dark = false) {
                Column {
                    ModelChip(runSettings(session, chat)) {}
                    SettingsBody(runSettings(session, chat))
                }
            }
        }
        compose.onNodeWithContentDescription("Claude Code").assertExists()
        compose.onNodeWithText("Haiku 5").performClick()
        assertEquals("haiku-5", chat.model)
        compose.onNodeWithContentDescription("Claude Code, Haiku 5").assertExists()
        compose.onNodeWithText("Device's choice").performClick()
        assertEquals("", chat.model)
    }

    @Test
    fun aChangeDuringATurnWaitsForTheNextOne() {
        compose.setContent { AitvarasTheme(dark = false) { ModelChip(settings("haiku-5", pending = true)) {} } }
        compose.onNodeWithContentDescription("Claude Code, Haiku 5, from the next message").assertExists()
    }

    @Test
    fun thePickerSaysWhatStopsAnAgentAndWhatItHasUsed() {
        val accounts = AccountChoice(listOf(claude, account("codex", ChatAgent.CODEX, SignInState.SIGNED_OUT)), "claude")
        assertTrue("a segment has no room for it", accounts.tiles)
        val used = UsageReading.of(listOf(UsageLimitView("five_hour", "5 hours", "5 h", null, true, 42u, null, null)), Instant.now())
        val options = accounts.options(ChatAgent.entries) { if (it.id == "claude") used else emptyList() }
        compose.setContent { AitvarasTheme(dark = false) { OptionList(options, "claude") {} } }
        compose.onNodeWithText("Signed out").assertExists()
        compose.onNodeWithContentDescription("Used: 5 hours 42%", useUnmergedTree = true).assertExists()
        assertEquals("Not installed", ChatModels.problem(SignInState.MISSING))
        assertNull("the device couldn't tell", ChatModels.problem(SignInState.UNKNOWN))
    }

    /** As the composer passes it on: only the core can tell what else it shows. */
    private fun OpenChat.turn(state: ChatState, window: ULong? = null) {
        val live = TranscriptLive(state = state, queue = emptyList(), stop = null, nextWakeupMs = null, context = window?.let { ContextGauge(1uL, it, 0uL, canCompact = false, compactQueued = false) })
        phone.remote.transcripts["c"]!!.onPatches(listOf(TranscriptPatch.Reset(emptyList(), 0uL, 0uL, live, null)))
        turnMoved()
    }

    @Test
    fun sendIsOffWhileTheModelIsGone() {
        val session = session("opus-5")
        session.open(session.devices.single(), "c")
        session.chat!!.draft = "Go on"
        fun ready() = sendOf(DockFace.of(session), session)!!.ready
        assertFalse(ready())
        phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(row("haiku-5")))))
        assertTrue(ready())
    }

    /** One whose server doesn't answer, or can't be asked, isn't gone. */
    @Test
    fun aLocalModelThatIsGoneHoldsSendToo() {
        val device = session().devices.single()
        val chat = row("server/qwen").copy(agent = ChatAgent.PI)
        for (state in LocalModelState.entries) assertEquals("$state", state == LocalModelState.GONE, ChatModels.holdsSend(device, chat) { state })
        assertFalse(ChatModels.holdsSend(device, chat) { null })
    }

    @Test
    fun anotherModelHasTheClockUntilTheTurnIsOver() {
        val session = session()
        session.open(session.devices.single(), "c")
        val chat = session.chat!!
        chat.turn(ChatState.SEEN)
        chat.modelChanged()
        assertFalse("nothing to wait for", chat.modelWaits)
        chat.turn(ChatState.RUNNING)
        chat.modelChanged()
        assertTrue(chat.modelWaits)
        chat.turn(ChatState.NEEDS_YOU)
        assertTrue(chat.modelWaits)
        chat.turn(ChatState.SEEN)
        assertFalse(chat.modelWaits)
    }

    /** The size a chat shows is its former model's until a turn on the new one has ended. */
    @Test
    fun aSizeIsNeverKeptForAnotherModel() {
        val session = session()
        session.open(session.devices.single(), "c")
        fun runsOn(model: String) {
            session.chat!!.modelChanged()
            phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(row(model)))))
        }
        fun size(model: String) = session.contextSizes.of(ChatAgent.CLAUDE_CODE, model)
        session.chat!!.turn(ChatState.SEEN, 1_000_000uL)
        assertEquals(1_000_000L, size("opus-6"))
        runsOn("haiku-5")
        // Also when the chat was closed and opened again since.
        session.closeChat()
        session.open(session.devices.single(), "c")
        val chat = session.chat!!
        chat.turn(ChatState.SEEN, 1_000_000uL)
        chat.turn(ChatState.RUNNING, 1_000_000uL)
        assertNull(size("haiku-5"))
        chat.turn(ChatState.SEEN, 200_000uL)
        assertEquals(200_000L, size("haiku-5"))
        // Changed during a turn, which still ends on the old one.
        chat.turn(ChatState.RUNNING, 200_000uL)
        runsOn("sonnet-5")
        chat.turn(ChatState.SEEN, 200_000uL)
        assertNull(size("sonnet-5"))
        chat.turn(ChatState.RUNNING, 200_000uL)
        chat.turn(ChatState.SEEN, 500_000uL)
        assertEquals(500_000L, size("sonnet-5"))
    }

    /** Another device may change the model: this one only sees another row. */
    @Test
    fun aSizeBelongsToTheModelItsTurnBeganOn() {
        val session = session()
        session.open(session.devices.single(), "c")
        val chat = session.chat!!
        fun runsOn(model: String) = phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(row(model)))))
        fun size(model: String) = session.contextSizes.of(ChatAgent.CLAUDE_CODE, model)
        chat.turn(ChatState.RUNNING)
        runsOn("haiku-5")
        chat.turn(ChatState.SEEN, 1_000_000uL)
        assertEquals(1_000_000L, size("opus-6"))
        chat.turn(ChatState.SEEN, 1_000_000uL)
        chat.turn(ChatState.RUNNING, 1_000_000uL)
        assertNull(size("haiku-5"))
        chat.turn(ChatState.SEEN, 200_000uL)
        assertEquals(200_000L, size("haiku-5"))
        assertEquals(1_000_000L, size("opus-6"))
    }

    @Test
    fun compactNowIsAMessageOfItsOwn() {
        val session = session()
        session.open(session.devices.single(), "c")
        session.chat!!.draft = "Half a thought"
        session.chat!!.compact()
        assertEquals(listOf("c" to "/compact"), phone.remote.messages)
        assertEquals("Half a thought", session.chat!!.draft)
    }

    @Test
    fun aContextSizeIsKeptOnceATurnReportedIt() {
        val kept = app.getSharedPreferences("sizes", Context.MODE_PRIVATE)
        val sizes = ContextSizes(kept)
        assertNull(sizes.of(ChatAgent.CLAUDE_CODE, "opus-6"))
        sizes.note("a", 200_000uL, ChatAgent.CLAUDE_CODE, "opus-6")
        sizes.note("a", 1uL, ChatAgent.CLAUDE_CODE, "")
        sizes.note("a", 0uL, ChatAgent.CLAUDE_CODE, "haiku-5")
        sizes.note("a", null, ChatAgent.CLAUDE_CODE, "haiku-5")
        val after = ContextSizes(kept)
        assertEquals(200_000L, after.of(ChatAgent.CLAUDE_CODE, "opus-6"))
        assertNull(after.of(ChatAgent.CLAUDE_CODE, ""))
        assertNull(after.of(ChatAgent.CLAUDE_CODE, "haiku-5"))
        assertNull("another agent's", after.of(ChatAgent.CODEX, "opus-6"))
        assertEquals(listOf("200k", "1M", "1.5M", "128k"), listOf(200_000L, 1_000_000L, 1_500_000L, 128_000L).map(ContextSizes::text))
        assertEquals("Default. 200k context. Best at hard work", modelHint(opus, 200_000L))
        assertEquals("", modelHint(haiku, null))
    }

    /** Also with one account per agent, both ready: the usage has no room in a segment. */
    @Test
    fun aSubchatsCardHasTilesWhenNothingIsWrong() {
        val session = session()
        says(details(claude, account("codex", ChatAgent.CODEX).copy(title = "Codex of work")))
        fun choice(agent: ChatAgent) = WorkerChoice("mac", "Mac", agent, "opus-6", "", worktrees = false, online = true)
        val card = WorkerCard(
            "s", "c", "general", "Because", listOf(choice(ChatAgent.CLAUDE_CODE), choice(ChatAgent.CODEX)),
            WorkerEdit("Check it", 0u, ChatMode.ASK, false), WorkerState.DRAFT, false,
        )
        compose.setContent { AitvarasTheme(dark = false) { WorkerStart(card, null, { session.devices.single() }, {}, session.contextSizes) {} } }
        compose.onNodeWithContentDescription("Claude Code, Opus 6").performClick()
        // Only a tile has the account's own name.
        compose.onNodeWithText("Codex of work").assertExists()
    }

    /** The card that starts a subchat has the composer's sheet, with a tile per agent and the sizes that are known. */
    @Test
    fun aSubchatsCardHasTheComposersTilesAndSizes() {
        val session = session()
        session.contextSizes.note("c", 200_000uL, ChatAgent.CLAUDE_CODE, "opus-6")
        says(details(claude, account("codex", ChatAgent.CODEX, SignInState.SIGNED_OUT)))
        fun choice(agent: ChatAgent, model: String) = WorkerChoice("mac", "Mac", agent, model, "", worktrees = false, online = true)
        val card = WorkerCard(
            "s", "c", "general", "Because", listOf(choice(ChatAgent.CLAUDE_CODE, "opus-6"), choice(ChatAgent.CODEX, "opus-6")),
            WorkerEdit("Check it", 0u, ChatMode.ASK, false), WorkerState.DRAFT, false,
        )
        val decided = mutableListOf<WorkerEdit?>()
        val live = TranscriptLive(state = ChatState.SEEN, queue = emptyList(), stop = null, nextWakeupMs = null, context = null, workers = listOf(card))
        session.open(session.devices.single(), "c")
        phone.remote.transcripts["c"]!!.onPatches(listOf(TranscriptPatch.Reset(emptyList(), 0uL, 0uL, live, null)))
        var direct by mutableStateOf(false)
        compose.setContent {
            AitvarasTheme(dark = false) {
                if (direct) WorkerStart(card, null, { session.devices.single() }, {}, session.contextSizes) { decided += it }
                else DecisionCards(session, session.devices.single(), "c", session.chat!!.transcript, emptyList())
            }
        }
        compose.onNodeWithContentDescription("Claude Code, Opus 6").performClick()
        compose.onNodeWithText("200k context", substring = true).assertExists()
        // A tile, which has room for the usage too. Its numbers come from the core, which the JVM doesn't have.
        compose.onNodeWithText("Signed out").assertExists()
        direct = true
        compose.onNodeWithContentDescription("Claude Code, Opus 6").performClick()
        compose.onNodeWithText("Codex").performClick()
        compose.onNodeWithText("Start").performClick()
        assertEquals("the tile chooses the agent", 1u, decided.single()!!.choice)
    }
}
