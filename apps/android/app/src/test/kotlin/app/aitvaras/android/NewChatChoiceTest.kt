package app.aitvaras.android

import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.SavedPick
import app.aitvaras.android.session.SavedPlace
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.DockFace
import app.aitvaras.android.ui.chat.AccountChoice
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.holding
import app.aitvaras.android.session.worksInFolder
import app.aitvaras.android.ui.chats.QuickHits
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.AttachmentKind
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.BundledPi
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.CoreException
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

    private fun account(id: String, agent: ChatAgent = ChatAgent.CLAUDE_CODE) = AgentAccount(id, agent, id, "", SignInState.SIGNED_IN, null, null, emptyList(), null)

    /** "a" has [first], "b" [second], both with Pi and [servers]. */
    private fun session(first: List<AgentAccount>, second: List<AgentAccount>, servers: List<ModelServerRow> = emptyList()): Session {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES")
        for (id in listOf("a", "b")) phone.remotes[id] = SilentRemote()
        val session = Session(phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined), nextStart = { _, _ -> null })
        runBlocking { session.connect(NoKeys, File("peers"), "Phone", "0") }
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf("a", "b").map { DeviceRow(it, it, true, DeviceLink.ONLINE, null, false, null, true) })))
        for ((id, accounts) in listOf("a" to first, "b" to second)) phone.remotes[id]!!.details!!.onPatches(listOf(DevicePatch.Reset(DeviceDetails(
            id, "1", DeviceUpdate.UpToDate, emptyList(), emptyList(), emptyList(), accounts = accounts, mayUse = true, pi = BundledPi("1", true), modelServers = servers,
        ))))
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf("general", "other").map { ProjectRow(it, it, it == "general", null, null, null, null, null) })))
        for (remote in phone.remotes.values) remote.projects!!.onPatches(listOf(ProjectsPatch.Reset(listOf(ProjectRow("other", "other", false, null, null, null, null, null).copy(folder = "/home/user/other")))))
        runBlocking { session.drafts.load() }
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
        val session = session(emptyList(), listOf(account("claude")), listOf(modelServer(checking = true)))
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

    /** The next new chat starts with the account this one used, not with the agent's first one. */
    @Test
    fun anAddedAccountIsTheNextChatsToo() {
        val session = session(listOf(account("claude"), account("claude@b2")), emptyList())
        session.startNewChat("general")
        session.on("a").choose(ChatAgent.CLAUDE_CODE, "claude@b2")
        assertEquals("claude@b2", session.starts("a").account)
        assertEquals("claude@b2", phone.remembered.toMap()["chats.agent"])
    }

    /** A device where nothing can run a chat offers to add an agent; one with a local model doesn't. */
    @Test
    fun aDeviceWithoutAnAgentTakesNoMessage() {
        val session = session(emptyList(), listOf(account("claude")))
        session.startNewChat("general")
        phone.remotes["a"]!!.details!!.onPatches(listOf(DevicePatch.Reset(session.devices.first { it.id == "a" }.details!!.copy(modelServers = emptyList()))))
        val chat = session.on("a")
        chat.draft = "Plan the garden"
        assertEquals("Add an agent to start chatting.", chat.problem)
        assertEquals(false, chat.canStart)
        assertEquals("the other one has an agent", null, session.on("b").problem)
        session.addAgent(session.devices.first { it.id == "a" })
        assertEquals("a" to Session.ADD_AGENT, session.settingsPage to session.markedSetting)
        assertNull(session.newChat)
    }

    /** An open chat: only the last agent's going takes its composer, not a local model's chat and not a device that takes back its permission. */
    @Test
    fun aChatWhoseDeviceLostItsLastAgentOffersOne() {
        val session = session(listOf(account("claude")), emptyList())
        fun chat(id: String, agent: ChatAgent) = ChatSummary(
            id = id, projectId = "other", title = id, glyph = "chat", archived = false, agentTitle = "", state = ChatState.SEEN, unseen = false, updatedMs = 1uL,
            mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
        ).copy(agent = agent)
        val remote = phone.remotes["a"]!!
        remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("cloud", ChatAgent.CLAUDE_CODE), chat("local", ChatAgent.PI)))))
        val device = session.devices.first { it.id == "a" }
        val details = device.details!!
        fun says(to: DeviceDetails) = remote.details!!.onPatches(listOf(DevicePatch.Reset(to)))
        session.open(device, "cloud")
        val open = session.chat!!
        assertEquals(DockFace.Write(open), DockFace.of(session))
        says(details.copy(accounts = emptyList()))
        assertEquals(DockFace.Instead(open, DockFace.Instead.Why.NoAgent), DockFace.of(session))
        // It took back its permission, and then says it has none.
        fun allows(it: Boolean) = phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("a", "a", true, DeviceLink.ONLINE, null, false, null, it)))))
        allows(false)
        assertEquals(false, session.devices.single().needsAgent)
        assertNotEquals(DockFace.Instead.Why.NoAgent, (DockFace.of(session) as? DockFace.Instead)?.why)
        allows(true)
        session.open(device, "local")
        assertEquals(DockFace.Write(session.chat!!), DockFace.of(session))
    }

    /** What a subchat runs on is for its own task; a chat's own pick is the project's next one too. */
    @Test
    fun aSubchatsModelIsNoChoiceForLater() {
        val session = session(listOf(account("claude")), emptyList())
        fun chat(id: String, parent: String?) = ChatSummary(
            id = id, projectId = "other", title = id, glyph = "chat", archived = false, agentTitle = "", state = ChatState.SEEN, unseen = false, updatedMs = 1uL,
            mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
        ).copy(agent = ChatAgent.CLAUDE_CODE, parent = parent)
        fun picks(row: ChatSummary) = runBlocking { session.remember(row, ChatAgent.CLAUDE_CODE, "opus", "low", "claude@b2") }
        picks(chat("sub", "own"))
        assertEquals(emptyList<Pair<String, String>>(), phone.remembered)
        picks(chat("own", null))
        assertEquals(mapOf("chats.agent" to "claude@b2", "chats.model" to "opus", "chats.effort" to "low"), phone.remembered.toMap())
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
        fun Session.ended() = SavedPlace(null, null, SavedPick.of(newPick?.values())).also { drafts.flush() }
        val before = session()
        before.startNewChat("other")
        before.on("b").chooseLocal("server/a")
        before.newChat!!.draft = "Plan the garden"

        // Ended again before the user went back to it.
        val between = before.ended().let { ended -> session().also { it.restore(ended) } }
        assertEquals(before.newPick, between.newPick)
        val after = between.ended().let { ended -> session().also { it.restore(ended) } }
        after.startNewChat()
        assertEquals("other", after.newChat!!.project.id)
        assertEquals("b", after.newChat!!.device!!.id)
        assertEquals(SilentRemote.Started(ChatAgent.PI, "server/a", null, ChatMode.ASK), after.starts("b"))

        // Its device is gone: no other one, with another agent, in its place.
        val without = run {
            before.drafts.flush()
            session().also { it.restore(SavedPlace(null, null, before.newPick!!.copy(device = "c"))) }
        }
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

    /** Opened before the devices are read: it takes one as soon as it is known, and the one its text was written for. */
    @Test
    fun aPageWithoutADeviceTakesOneOnceItIsKnown() {
        val session = session(listOf(account("claude")), listOf(account("claude")))
        fun knows(vararg ids: String) =
            phone.devices.onPatches(listOf(DevicesPatch.Reset(ids.map { DeviceRow(it, it, true, DeviceLink.ONLINE, null, false, null, true) })))
        knows()
        session.startNewChat("other")
        val chat = session.newChat!!
        assertNull(chat.device)
        assertTrue(chat.problem!!.startsWith("Pair a Mac or a server first."))
        knows("a", "b")
        assertEquals("a", chat.device!!.id)
        // One that is gone isn't swapped for another.
        chat.device = session.devices.first { it.id == "b" }
        knows("a")
        assertEquals("b", chat.device!!.id)
    }

    @Test
    fun aWorktreeIsForTheProjectItWasChosenIn() {
        val session = session(listOf(account("claude")), emptyList())
        val git = session.projects.rows.map { it.copy(storage = ProjectStorage.Git) }
        session.startNewChat("other")
        val chat = session.newChat!!
        chat.choose(git.last())
        chat.worktree = true
        assertTrue(chat.worktree)
        chat.choose(git.last().copy(id = "third"))
        assertFalse(chat.worktree)
    }

    /** Written for a local default without a named model: it waits for a model there, and no cloud agent gets it. */
    @Test
    fun textForAnUnnamedLocalDefaultStaysLocalWithoutAServer() {
        phone.defaults = NewChatDefaultsView("pi", null, "", "", ChatMode.ASK)
        val session = session(listOf(account("claude")), emptyList(), listOf(modelServer(serverModel("a"))))
        fun noServers() = phone.remotes["a"]!!.details!!.onPatches(
            listOf(DevicePatch.Reset(session.devices.first { it.id == "a" }.details!!.copy(modelServers = emptyList()))),
        )
        session.startNewChat("general")
        val chat = session.on("a")
        chat.draft = "Plan the garden"
        noServers()
        assertEquals(ChatAgent.PI, chat.agent)
        // Nothing written: the device's own agent, as for any default it can't run.
        chat.draft = ""
        assertEquals(ChatAgent.CLAUDE_CODE, chat.agent)
    }

    /** It stays local whatever else is done to the draft, and however it came back. */
    @Test
    fun aDraftForAnUnnamedLocalDefaultNeverTurnsToACloudAgentByItself() {
        phone.defaults = NewChatDefaultsView("pi", null, "", "", ChatMode.ASK)
        val servers = listOf(modelServer(serverModel("a")))
        fun Session.loseServers() = phone.remotes["a"]!!.details!!.onPatches(
            listOf(DevicePatch.Reset(devices.first { it.id == "a" }.details!!.copy(modelServers = emptyList()))),
        )
        fun new(write: NewChat.() -> Unit): Pair<Session, NewChat> {
            val session = session(listOf(account("claude")), emptyList(), servers)
            session.startNewChat("general")
            return session to session.on("a").also(write)
        }
        fun NewChat.addFile() = attachments.restore(listOf(AttachmentView("file", "plan.txt", AttachmentKind.FILE, "text/plain", 1uL, null, null, null, null, null)))

        val typesOn = new { draft = "Plan" }
        typesOn.first.loseServers()
        typesOn.second.draft = "Plan the garden"
        assertEquals("typed on", ChatAgent.PI, typesOn.second.agent)

        val effort = new { draft = "Plan"; effort = "high" }
        effort.second.draft = "Plan the garden"
        effort.first.loseServers()
        assertEquals("an effort was picked", ChatAgent.PI, effort.second.agent)

        val file = new { addFile() }
        file.first.loseServers()
        assertEquals("only a file", ChatAgent.PI, file.second.agent)
        file.second.attachments.remove(file.second.attachments.items.single())
        assertEquals("nothing waits any more", ChatAgent.CLAUDE_CODE, file.second.agent)

        val changed = new { draft = "Plan" }
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.ASK)
        changed.second.readDefaults()
        changed.first.loseServers()
        changed.second.draft = "Plan the garden"
        assertEquals("the default changed", ChatAgent.PI, changed.second.agent)

        // Android ended the app, and the server is gone when it is back.
        phone.defaults = NewChatDefaultsView("pi", null, "", "", ChatMode.ASK)
        new { draft = "Plan" }.first.drafts.flush()
        phone.defaultsWait = CompletableDeferred()
        val after = session(listOf(account("claude")), emptyList())
        after.loseServers()
        after.startNewChat("general")
        assertEquals("Plan" to ChatAgent.PI, after.newChat!!.run { draft to agent })
        phone.defaultsWait!!.complete(Unit)
        after.newChat!!.draft = "Plan the garden"
        assertEquals("back after a restart", ChatAgent.PI, after.newChat!!.agent)
    }

    /** The device it was picked on no longer counts, the one it is written for does. */
    @Test
    fun aDraftMovedToAnotherDeviceStaysLocalThere() {
        val servers = listOf(modelServer(serverModel("a")))
        val session = session(listOf(account("claude")), listOf(account("claude")), servers)
        session.startNewChat("general")
        val chat = session.on("a")
        chat.chooseLocal("server/a")
        chat.draft = "Plan"
        session.on("b")
        assertEquals("local on b", ChatAgent.PI, chat.agent)
        phone.remotes["b"]!!.details!!.onPatches(listOf(DevicePatch.Reset(session.devices.first { it.id == "b" }.details!!.copy(modelServers = emptyList()))))
        assertEquals("b lost its server", ChatAgent.PI, chat.agent)

        // The same after a restart.
        session.drafts.flush()
        val after = session(listOf(account("claude")), listOf(account("claude")))
        after.startNewChat("general")
        assertEquals(Triple("b", "Plan", ChatAgent.PI), after.newChat!!.run { Triple(device?.id, draft, agent) })
    }

    /** Another project was chosen while it started: after a failed start it is still for a local model. */
    @Test
    fun aFailedStartKeepsWhatItsTextWasWrittenFor() {
        phone.defaults = NewChatDefaultsView("pi", null, "", "", ChatMode.ASK)
        val session = session(listOf(account("claude")), emptyList(), listOf(modelServer(serverModel("a"))))
        session.startNewChat("general")
        session.on("a").draft = "Plan the garden"
        session.newChat!!.start()
        session.newChat!!.choose(session.projects.rows.first { it.id == "other" })
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.FULL_ACCESS)
        phone.remotes["a"]!!.starts.completeExceptionally(CoreException.Unreachable("Gone"))
        session.startNewChat("general")
        assertEquals(listOf("Plan the garden", ChatAgent.PI, ""), session.newChat!!.run { listOf(draft, agent, model) })
    }

    /** Picked alone, it is a choice like any other: defaults that come late leave it, and it comes back with its text. */
    @Test
    fun anEffortAloneIsTheUsersChoice() {
        phone.defaultsWait = CompletableDeferred()
        phone.defaults = NewChatDefaultsView("claude", null, "", "low", ChatMode.ASK)
        val before = session(listOf(account("claude")), emptyList())
        before.startNewChat("general")
        before.on("a").effort = "high"
        phone.defaultsWait!!.complete(Unit)
        assertEquals("high", before.newChat!!.effort)
        before.newChat!!.draft = "Plan the garden"
        before.drafts.flush()
        val after = session(listOf(account("claude")), emptyList())
        after.startNewChat("general")
        assertEquals("high", after.newChat!!.effort)
    }

    /** A quick hit empties the field it was typed into, but never a message that is on its way. */
    @Test
    fun aQuickHitLeavesAMessageOnItsWay() {
        val session = session(listOf(account("claude")), emptyList())
        session.startNewChat("general")
        val chat = session.on("a")
        chat.draft = "other"
        val hit = QuickHits.of(session, chat).first { it.title == "other" }
        chat.start()
        hit.open()
        phone.remotes["a"]!!.starts.completeExceptionally(CoreException.Unreachable("Gone"))
        session.startNewChat("general")
        assertEquals("other", session.newChat!!.draft)
        QuickHits.of(session, session.newChat!!).first { it.title == "other" }.open()
        assertEquals("", session.newChat!!.draft)
    }

    @Test
    fun aDeviceChosenWithNothingElseSurvivesToo() {
        val before = session(listOf(account("claude")), emptyList(), listOf(modelServer(checking = true)))
        before.startNewChat("general")
        before.on("b").draft = "Plan the garden"
        assertEquals(ChatAgent.PI, before.newChat!!.agent)
        before.leaveNewChat()
        val after = session(listOf(account("claude")), emptyList(), listOf(modelServer(checking = true)))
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
            before.leaveNewChat()
            val after = session(listOf(account("claude")), emptyList())
            after.restore(SavedPlace(null, null, SavedPick.of(before.newPick?.values())))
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
        // Nor when its server is removed.
        phone.remotes["a"]!!.details!!.onPatches(listOf(DevicePatch.Reset(session.devices.first { it.id == "a" }.details!!.copy(modelServers = emptyList()))))
        assertEquals(ChatAgent.PI, chat.agent)
    }

    /** The same when the app ended before the default changed. A mode chosen for it comes back, too. */
    @Test
    fun textForALocalDefaultStaysLocalAfterARestart() {
        phone.defaults = NewChatDefaultsView("pi", null, "server/a", "", ChatMode.AUTO)
        val servers = listOf(modelServer(serverModel("a")))
        val before = session(listOf(account("claude")), emptyList(), servers)
        before.startNewChat("general")
        before.on("a").draft = "Plan the garden"
        before.newChat!!.choose(ChatMode.ASK)
        before.drafts.flush()
        phone.defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.FULL_ACCESS)
        val after = session(listOf(account("claude")), emptyList(), servers)
        after.startNewChat("general")
        val chat = after.newChat!!
        assertEquals("Plan the garden", chat.draft)
        assertEquals(ChatAgent.PI to "server/a", chat.agent to chat.model)
        assertEquals(ChatMode.ASK, chat.mode)
        // What isn't written for it follows the default.
        chat.draft = ""
        after.leaveNewChat()
        after.startNewChat("general")
        assertEquals(ChatAgent.CLAUDE_CODE, after.newChat!!.agent)
    }

    /** The default's effort was for its own agent, also where the other one knows the same level. */
    @Test
    fun aModelOfAnotherAgentStartsAtItsOwnEffort() {
        phone.defaults = NewChatDefaultsView("claude", null, "opus", "high", ChatMode.AUTO)
        val session = session(listOf(account("codex", ChatAgent.CODEX)), emptyList())
        session.startNewChat("general")
        val chat = session.on("a")
        chat.choose(ChatModel("large", "Large", "", listOf("low", "high"), null, true, false))
        assertEquals("large" to "", chat.model to chat.effort)
    }

    /** #637: a default model in the settings is kept as its kind's name; a chat's id comes first. */
    @Test
    fun aDefaultModelIsFoundByItsKind() {
        val models = listOf(ChatModel("opus-6", "Opus 6", "", emptyList(), null, true, false, "opus"), ChatModel("opus-5", "Opus 5", "", emptyList(), null, false, true))
        assertEquals("opus-6", models.holding("opus")?.id)
        assertEquals("opus-5", models.holding("opus-5")?.id)
        assertNull(models.holding("sonnet"))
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

    /** Each project has its own text, with what was picked for it; what is written goes along to another project. */
    @Test
    fun aProjectsTextAndPickStayWithItAndComeBackAfterACrash() {
        val servers = listOf(modelServer(serverModel("a")))
        fun session() = session(listOf(account("claude")), listOf(account("claude")), servers)
        val before = session()
        before.startNewChat("other")
        before.on("b").chooseLocal("server/a")
        before.newChat!!.draft = "Plan the garden"
        before.leaveNewChat()
        before.startNewChat("general")
        assertEquals("", before.newChat!!.draft)
        before.newChat!!.draft = "Something else"
        before.leaveNewChat()

        // A crash leaves only what the core has.
        val after = session()
        after.startNewChat("other")
        val chat = after.newChat!!
        assertEquals(listOf("Plan the garden", "b", "server/a"), listOf(chat.draft, chat.device!!.id, chat.shownModel))
        after.startNewChat("general")
        after.newChat!!.draft = ""
        // Nothing is written here, so the other project's own shows.
        after.newChat!!.choose(after.projects.rows.first { it.id == "other" })
        assertEquals(listOf("Plan the garden", "b", ChatAgent.PI), after.newChat!!.run { listOf(draft, device!!.id, agent) })
        after.newChat!!.choose(after.projects.rows.first { it.id == "general" })
        assertEquals("Plan the garden", after.newChat!!.draft)
        after.leaveNewChat()
        after.startNewChat("other")
        assertEquals("", after.newChat!!.draft)
    }

    /** What is typed while it starts goes along into the chat; a failed start keeps it all. */
    @Test
    fun whatIsTypedWhileItStartsGoesIntoTheChat() {
        val session = session(listOf(account("claude")), emptyList())
        session.startNewChat("general")
        val chat = session.on("a")
        chat.draft = "Plan the garden"
        chat.start()
        chat.draft = "And the balcony"
        phone.remotes["a"]!!.starts.complete("chat")
        assertEquals(setOf("chat"), session.drafts.chats)
        session.startNewChat("general")
        assertEquals("", session.newChat!!.draft)
        session.on("a").draft = "Again"
        phone.remotes["a"]!!.starts = CompletableDeferred<String>().also { it.completeExceptionally(CoreException.Unreachable("Gone")) }
        session.newChat!!.start()
        assertEquals("Again", session.newChat!!.draft)
    }

    /** What waits there was written for a local model: it doesn't go to the cloud because more text came. */
    @Test
    fun textThatJoinsADraftTakesOnWhatWasPickedForIt() {
        val session = session(listOf(account("claude")), listOf(account("claude")), listOf(modelServer(serverModel("a"))))
        session.startNewChat("other")
        session.on("b").chooseLocal("server/a")
        session.newChat!!.draft = "Private"
        session.leaveNewChat()
        session.startNewChat("general")
        session.newChat!!.draft = "New"
        session.newChat!!.choose(session.projects.rows.first { it.id == "other" })
        assertEquals(listOf("New\nPrivate", "b", ChatAgent.PI, "server/a"), session.newChat!!.run { listOf(draft, device!!.id, agent, shownModel) })
    }

    /** Another project chosen while a chat starts: its draft isn't sent or moved, and the message that is on its way isn't left behind. */
    @Test
    fun choosingAnotherProjectWhileItStartsTouchesNoDraft() {
        fun starting(): Session {
            val session = session(listOf(account("claude")), emptyList())
            session.startNewChat("other")
            session.newChat!!.draft = "Old"
            session.leaveNewChat()
            session.startNewChat("general")
            session.on("a").choose(opus)
            session.newChat!!.draft = "New"
            session.newChat!!.start()
            session.newChat!!.choose(session.projects.rows.first { it.id == "other" })
            assertEquals("Old", session.newChat!!.draft)
            return session
        }
        val started = starting()
        phone.remotes["a"]!!.starts.complete("chat")
        assertEquals(emptySet<String>(), started.drafts.chats)
        started.startNewChat("general")
        assertEquals("", started.newChat!!.draft)
        started.startNewChat("other")
        assertEquals("Old", started.newChat!!.draft)

        phone.drafts.clear()
        val failed = starting()
        phone.remotes["a"]!!.starts.completeExceptionally(CoreException.Unreachable("Gone"))
        failed.startNewChat("general")
        assertEquals(listOf("New", "opus"), failed.newChat!!.run { listOf(draft, model) })
    }

    /** On the same page or on another one: only a message that is sent leaves its draft, and no other joins it. */
    @Test
    fun aMessageOnItsWayStaysWhereItIs() {
        for (anotherPage in listOf(false, true)) {
            phone.drafts.clear()
            val session = session(listOf(account("claude")), emptyList())
            fun choose(project: String) = session.newChat!!.choose(session.projects.rows.first { it.id == project })
            session.startNewChat("other")
            session.newChat!!.draft = "Old"
            session.leaveNewChat()
            session.startNewChat("general")
            session.on("a").draft = "New"
            session.newChat!!.start()
            if (anotherPage) {
                session.leaveNewChat()
                session.startNewChat("other")
                choose("general")
            }
            choose("other")
            if (!anotherPage) choose("general")
            phone.remotes["a"]!!.starts.complete("chat")
            assertEquals(emptySet<String>(), session.drafts.chats)
            session.startNewChat("other")
            assertEquals("Old", session.newChat!!.draft)
            session.startNewChat("general")
            assertEquals("", session.newChat!!.draft)
        }
    }

    /** The page stays where the user went, and after a failed start the text goes along again. */
    @Test
    fun aStartThatEndsLeavesTheUserWhereTheyAre() {
        val session = session(listOf(account("claude")), emptyList())
        fun choose(project: String) = session.newChat!!.choose(session.projects.rows.first { it.id == project })
        session.startNewChat("general")
        session.on("a").draft = "New"
        session.newChat!!.start()
        phone.remotes["a"]!!.starts.completeExceptionally(CoreException.Unreachable("Gone"))
        choose("other")
        assertEquals("New", session.newChat!!.draft)

        phone.remotes["a"]!!.starts = CompletableDeferred()
        session.newChat!!.start()
        choose("general")
        phone.remotes["a"]!!.starts.complete("chat")
        assertEquals("general", session.newChat!!.project.id)
    }

    /** An account whose list wasn't read offers none, never another account's: the check there uses its own. */
    @Test
    fun `an account offers only its own models`() {
        val model = ChatModel("a", "A", "", emptyList(), null, true, false, null)
        val first = account("codex", ChatAgent.CODEX).copy(models = listOf(model))
        val work = account("codex@work", ChatAgent.CODEX)
        assertEquals(listOf(model), AccountChoice(listOf(first, work), "codex").models)
        assertEquals(emptyList<ChatModel>(), AccountChoice(listOf(first, work), "codex@work").models)
        assertEquals("a removed account", emptyList<ChatModel>(), AccountChoice(listOf(work), "codex").models)
        assertNull("the device named no accounts", AccountChoice(emptyList(), "codex").models)
    }

    /** Then a new chat there gets its own worktree by default. */
    @Test
    fun aChatThatWaitsForTheUserStillWorksInTheFolder() {
        fun chat(state: ChatState, archived: Boolean = false) = ChatSummary(
            id = "a", projectId = "p", title = "a", glyph = "chat", archived = archived, agentTitle = "Codex", state = state, unseen = false, updatedMs = 1uL,
            mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
        )
        for (state in listOf(ChatState.RUNNING, ChatState.NEEDS_YOU)) {
            assertEquals(true, chat(state).worksInFolder("p"))
            assertEquals(false, chat(state).worksInFolder("other"))
            assertEquals(false, chat(state, archived = true).worksInFolder("p"))
        }
        assertEquals(false, chat(ChatState.SEEN).worksInFolder("p"))
    }
}
