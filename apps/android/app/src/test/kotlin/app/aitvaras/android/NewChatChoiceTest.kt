package app.aitvaras.android

import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.SavedPick
import app.aitvaras.android.session.SavedPlace
import app.aitvaras.android.session.Session
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.BundledPi
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.ModelServerRow
import uniffi.aitvaras_viewmodels.NewChatDefaultsView
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.SignInState

/** On what a new chat really starts, over two devices with different agents. */
@RunWith(RobolectricTestRunner::class)
class NewChatChoiceTest {
    private val phone = SilentCore()
    private val opus = ChatModel("opus", "Opus", "", emptyList(), null, true, false)

    private fun account(id: String, agent: ChatAgent = ChatAgent.CLAUDE_CODE) = AgentAccount(id, agent, id, "", SignInState.SIGNED_IN, null, null, emptyList())

    /** "a" has [first], "b" [second], both with Pi and [servers]. */
    private fun session(first: List<AgentAccount>, second: List<AgentAccount>, servers: List<ModelServerRow> = emptyList()): Session {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES")
        for (id in listOf("a", "b")) phone.remotes[id] = SilentRemote()
        val session = Session(phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined))
        runBlocking { session.connect(NoKeys, File("peers"), "Phone", "0") }
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf("a", "b").map { DeviceRow(it, it, true, DeviceLink.ONLINE, null, false, null, true) })))
        for ((id, accounts) in listOf("a" to first, "b" to second)) phone.remotes[id]!!.details!!.onPatches(listOf(DevicePatch.Reset(DeviceDetails(
            id, "1", DeviceUpdate.UpToDate, emptyList(), emptyList(), emptyList(), accounts = accounts, mayUse = true, pi = BundledPi("1", true), modelServers = servers,
        ))))
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf("general", "other").map { ProjectRow(it, it, true, null, null, null, null, null) })))
        return session
    }

    private fun Session.on(device: String) = newChat!!.also { it.device = devices.first { row -> row.id == device } }

    /** Starts it and leaves, so that nothing opens. */
    private fun Session.starts(device: String): SilentRemote.Started {
        val chat = on(device)
        chat.draft = "Plan the garden"
        chat.start()
        leaveNewChat()
        phone.remotes[device]!!.starts.complete("chat")
        return phone.remotes[device]!!.started.single()
    }

    @Test
    fun withoutAnAgentItRunsLocallyWhichIsNoChoiceForLater() {
        val session = session(emptyList(), listOf(account("claude")))
        session.startNewChat("general")
        assertEquals(ChatAgent.CLAUDE_CODE, session.on("b").agent)
        assertEquals(ChatAgent.PI, session.starts("a").agent)
        assertEquals(emptyList<Pair<String, String>>(), phone.remembered)
    }

    @Test
    fun aLocalDefaultGivesWayToTheDevicesOwnAccountAndItsModelCanBePicked() {
        phone.defaults = NewChatDefaultsView("pi", null, "", "", ChatMode.ASK)
        val session = session(listOf(account("claude:work")), listOf(account("claude")))
        session.startNewChat("general")
        val chat = session.on("a")
        assertEquals(ChatAgent.CLAUDE_CODE, chat.agent)
        chat.choose(opus)
        assertEquals("opus", chat.model)
        // The other device doesn't have that account.
        assertNull(session.starts("b").account)
        assertEquals("claude", phone.remembered.toMap()["chats.agent"])
    }

    @Test
    fun theDevicesOnlyAccountIsNamed() {
        phone.defaults = NewChatDefaultsView("pi", null, "", "", ChatMode.ASK)
        val session = session(listOf(account("claude:work")), emptyList())
        session.startNewChat("general")
        assertEquals("claude:work", session.starts("a").account)
    }

    /** What was written for a local model doesn't go to the cloud because the user looked at something else, or its server is gone. */
    @Test
    fun aPickedLocalModelStaysWithTheText() {
        val session = session(listOf(account("claude")), listOf(account("claude")), listOf(modelServer(serverModel("a"))))
        session.startNewChat("general")
        session.on("a").chooseLocal("server/a")
        session.newChat!!.draft = "Plan the garden"
        session.leaveNewChat()
        session.startNewChat()
        assertEquals(ChatAgent.PI, session.newChat!!.agent)
        phone.remotes["a"]!!.details!!.onPatches(listOf(DevicePatch.Reset(session.newChat!!.device!!.details!!.copy(modelServers = emptyList()))))
        assertEquals(SilentRemote.Started(ChatAgent.PI, "server/a", null, ChatMode.ASK), session.starts("a"))
        assertEquals("server/a", phone.remembered.toMap()["chats.model"])

        // The next one, and one for another project, start afresh.
        session.startNewChat("general")
        assertEquals(ChatAgent.CLAUDE_CODE, session.newChat!!.agent)
        session.on("a").chooseLocal("server/a")
        session.newChat!!.draft = "Something else"
        session.leaveNewChat()
        session.startNewChat("other")
        assertEquals(ChatAgent.CLAUDE_CODE, session.newChat!!.agent)
    }

    /** Android ends an app in the background: the text comes back, and so does what it was written for. */
    @Test
    fun aPickedLocalModelSurvivesTheEndOfTheApp() {
        val servers = listOf(modelServer(serverModel("a")))
        fun session() = session(listOf(account("claude")), listOf(account("claude")), servers)
        fun Session.ended() = SavedPlace(null, null, "", newDraft, SavedPick.of(newPick?.values()))
        val before = session()
        before.startNewChat("other")
        before.on("b").chooseLocal("server/a")
        before.newChat!!.draft = "Plan the garden"

        // Ended again before the user went back to it.
        val between = session().also { it.restore(before.ended()) }
        assertEquals(before.newPick, between.newPick)
        val after = session().also { it.restore(between.ended()) }
        after.startNewChat()
        assertEquals("other", after.newChat!!.project.id)
        assertEquals("b", after.newChat!!.device!!.id)
        assertEquals(SilentRemote.Started(ChatAgent.PI, "server/a", null, ChatMode.ASK), after.starts("b"))

        // Its device is gone: no other one, with another agent, in its place.
        val without = session().also { it.restore(SavedPlace(null, null, "", "Plan", before.newPick!!.copy(device = "c"))) }
        without.startNewChat()
        assertNull(without.newChat!!.device)
        assertEquals(false, without.newChat!!.canStart)
        // It was only not known yet.
        without.leaveNewChat()
        phone.remotes["c"] = SilentRemote()
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf("a", "c").map { DeviceRow(it, it, true, DeviceLink.ONLINE, null, false, null, true) })))
        without.startNewChat()
        assertEquals("c", without.newChat!!.device!!.id)
        assertEquals(ChatAgent.PI, without.newChat!!.agent)
    }

    @Test
    fun aDeviceChosenWithNothingElseSurvivesToo() {
        val before = session(listOf(account("claude")), emptyList())
        before.startNewChat("general")
        before.on("b").draft = "Plan the garden"
        assertEquals(ChatAgent.PI, before.newChat!!.agent)
        val after = session(listOf(account("claude")), emptyList())
        after.restore(SavedPlace(null, null, "", before.newDraft, before.newPick))
        after.startNewChat("general")
        assertEquals(ChatAgent.PI, after.starts("b").agent)
    }

    /** A stricter mode the user chose comes back; Full access is chosen again. */
    @Test
    fun theChosenModeSurvivesTooButNotFullAccess() {
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.AUTO)
        for ((chosen, back) in listOf(ChatMode.ASK to ChatMode.ASK, ChatMode.FULL_ACCESS to ChatMode.AUTO)) {
            val before = session(listOf(account("claude")), emptyList())
            before.startNewChat("general")
            before.on("a").choose(chosen)
            before.newChat!!.draft = "Plan the garden"
            val after = session(listOf(account("claude")), emptyList())
            after.restore(SavedPlace(null, null, "", before.newDraft, SavedPick.of(before.newPick?.values())))
            after.startNewChat()
            assertEquals(back, after.newChat!!.mode)
        }
    }

    /** The user chose Ask: another device doesn't make that the usual Full access. */
    @Test
    fun aStricterModeGoesAlongToAnotherDevice() {
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.FULL_ACCESS)
        val session = session(listOf(account("claude")), listOf(account("claude")))
        session.startNewChat("general")
        session.on("a").choose(ChatMode.ASK)
        assertEquals(ChatMode.ASK, session.on("b").mode)
    }

    /** Full access was for the first device; the Ask from before it still counts on the next one. */
    @Test
    fun askComesBackWhenFullAccessStaysBehind() {
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.FULL_ACCESS)
        val session = session(listOf(account("claude")), listOf(account("claude")))
        session.startNewChat("general")
        session.on("a").choose(ChatMode.ASK)
        session.newChat!!.choose(ChatMode.FULL_ACCESS)
        assertEquals(ChatMode.FULL_ACCESS, session.newChat!!.mode)
        assertEquals(ChatMode.ASK, session.on("b").mode)
    }

    /** The default's account isn't on the device: the same agent there, not one nobody set up. */
    @Test
    fun aMissingAccountFallsBackToTheSameAgent() {
        phone.defaults = NewChatDefaultsView("claude", "claude:work", "", "", ChatMode.AUTO)
        val lab = account("claude:lab")
        val codex = account("codex", ChatAgent.CODEX)
        val session = session(listOf(codex, lab), listOf(codex))
        session.startNewChat("general")
        assertEquals(SilentRemote.Started(ChatAgent.CLAUDE_CODE, null, "claude:lab", ChatMode.AUTO), session.starts("a"))
        session.startNewChat("general")
        assertEquals(SilentRemote.Started(ChatAgent.CODEX, null, null, ChatMode.AUTO), session.starts("b"))
    }

    /** Text without a choice follows the defaults, also ones changed while the user looked at something else. */
    @Test
    fun whatWasntChosenFollowsChangedDefaults() {
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.AUTO)
        val session = session(listOf(account("claude"), account("codex", ChatAgent.CODEX)), emptyList())
        session.startNewChat("general")
        val chat = session.on("a")
        chat.draft = "Plan the garden"
        session.leaveNewChat()
        phone.defaults = NewChatDefaultsView("codex", null, "", "", ChatMode.ASK)
        session.startNewChat()
        assertEquals("the same chat goes on", chat, session.newChat)
        assertEquals(ChatAgent.CODEX to ChatMode.ASK, chat.agent to chat.mode)

        // What the user chose stays.
        chat.choose(ChatAgent.CLAUDE_CODE)
        session.leaveNewChat()
        session.startNewChat()
        assertEquals(ChatAgent.CLAUDE_CODE, chat.agent)
    }

    /** An effort alone is a choice, too; it isn't one for the agent a device has instead. */
    @Test
    fun theEffortStaysWithWhatItWasChosenFor() {
        phone.defaults = NewChatDefaultsView("claude", null, "opus", "high", ChatMode.AUTO)
        val session = session(listOf(account("claude")), listOf(account("codex", ChatAgent.CODEX)))
        session.startNewChat("general")
        val chat = session.on("a")
        chat.draft = "Plan the garden"
        assertEquals("high", chat.effort)
        assertEquals("", session.on("b").effort)
        session.on("a").effort = "low"
        session.leaveNewChat()
        session.startNewChat()
        assertEquals("opus" to "low", chat.model to chat.effort)
    }

    /** Written while a local model was the default: a cloud agent as the new one doesn't get it. */
    @Test
    fun textForALocalDefaultStaysLocal() {
        phone.defaults = NewChatDefaultsView("pi", null, "server/a", "", ChatMode.ASK)
        val session = session(listOf(account("claude")), emptyList(), listOf(modelServer(serverModel("a"))))
        session.startNewChat("general")
        val chat = session.on("a")
        chat.draft = "Plan the garden"
        session.leaveNewChat()
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.FULL_ACCESS)
        session.startNewChat()
        assertEquals(ChatAgent.PI to "server/a", chat.agent to chat.model)
        assertEquals(ChatMode.ASK, chat.mode)
    }

    /** Full access for one device isn't Full access for another. */
    @Test
    fun chosenFullAccessIsForOneDevice() {
        val session = session(listOf(account("claude")), listOf(account("claude")))
        session.startNewChat("general")
        val usual = session.on("b").mode
        session.on("a").choose(ChatMode.FULL_ACCESS)
        assertEquals(ChatMode.FULL_ACCESS, session.on("a").mode)
        assertEquals(usual, session.on("b").mode)
    }

    /** The defaults of the next project can't be read: it doesn't get the mode of the one before. */
    @Test
    fun anUnreadProjectStartsInAsk() {
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.FULL_ACCESS)
        val session = session(listOf(account("claude")), emptyList())
        session.startNewChat("general")
        val chat = session.on("a")
        assertEquals(ChatMode.FULL_ACCESS, chat.mode)
        phone.defaultsWait = CompletableDeferred()
        chat.choose(session.projects.rows.first { it.id == "other" })
        chat.choose(opus)
        assertEquals(ChatMode.ASK, chat.mode)
    }

    /** projects.md, "New chats run on". */
    @Test
    fun aNewChatStartsWhereItsProjectWasCreatedOrItsFilesStay() {
        val session = session(emptyList(), emptyList())
        val other = ProjectRow("other", "other", false, null, null, null, null, null)
        fun starts(project: ProjectRow): String? {
            phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project))))
            session.startNewChat("other")
            return session.newChat!!.device?.id.also { session.leaveNewChat() }
        }
        assertEquals("a", starts(other.copy(createdOn = "a")))
        assertEquals("b", starts(other.copy(createdOn = "b")))
        assertEquals("b", starts(other.copy(createdOn = "a", storage = ProjectStorage.OneDevice("b"))))

        // "a" says nothing about its folder until it lets the phone in: the chat doesn't quietly go elsewhere.
        fun folder(device: String, path: String?) = phone.remotes[device]!!.projects!!.onPatches(listOf(ProjectsPatch.Reset(listOf(other.copy(folder = path)))))
        folder("b", "/home/user/other")
        assertEquals("a", starts(other.copy(createdOn = "a")))
        folder("a", null)
        assertEquals("b", starts(other.copy(createdOn = "a")))
    }

    @Test
    fun defaultsThatComeLateDontReplaceAPick() {
        phone.defaultsWait = CompletableDeferred()
        val session = session(listOf(account("claude")), emptyList(), listOf(modelServer(serverModel("a"))))
        session.startNewChat("general")
        session.on("a").chooseLocal("server/a")
        phone.defaultsWait!!.complete(Unit)
        assertEquals("server/a", session.newChat!!.shownModel)
        assertEquals(ChatAgent.PI, session.newChat!!.agent)
    }

    /** A default that isn't read yet may be a local model: nothing starts on Claude Code meanwhile. */
    @Test
    fun nothingStartsBeforeTheDefaultsAreRead() {
        phone.defaultsWait = CompletableDeferred()
        phone.defaults = NewChatDefaultsView("pi", null, "", "", ChatMode.ASK)
        val session = session(listOf(account("claude")), emptyList(), listOf(modelServer(serverModel("a"))))
        session.startNewChat("general")
        val chat = session.on("a")
        chat.draft = "Plan the garden"
        assertEquals(false, chat.canStart)
        chat.choose(ChatMode.AUTO)
        assertEquals("a mode names no agent", false, chat.canStart)
        phone.defaultsWait!!.complete(Unit)
        assertEquals(SilentRemote.Started(ChatAgent.PI, null, null, ChatMode.AUTO), session.starts("a"))
    }
}
