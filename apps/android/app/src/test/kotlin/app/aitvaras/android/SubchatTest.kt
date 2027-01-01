package app.aitvaras.android

import uniffi.aitvaras_viewmodels.SettledView
import uniffi.aitvaras_viewmodels.SettledMark
import uniffi.aitvaras_viewmodels.Markdown
import androidx.compose.foundation.layout.Column
import app.aitvaras.android.ui.chats.chatFolders
import app.aitvaras.android.ui.chats.ChatsScreen
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.session.NewChat
import uniffi.aitvaras_viewmodels.ProposalServerView
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performTouchInput
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.ChatSet
import app.aitvaras.android.session.ModeLimit
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.PlacedSubchat
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.StartOffer
import app.aitvaras.android.ui.chat.AccountChoice
import app.aitvaras.android.session.StartPicks
import app.aitvaras.android.session.SubchatCard
import app.aitvaras.android.session.Subchats
import app.aitvaras.android.ui.chat.CardSource
import app.aitvaras.android.ui.chat.LocalCardSource
import app.aitvaras.android.ui.chat.TranscriptRowView
import app.aitvaras.android.ui.chat.WorkerStart
import app.aitvaras.android.ui.chat.cardLabel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.SignInState
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.SubchatRow
import uniffi.aitvaras_viewmodels.SubchatsPatch
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.WorkerCard
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.WorkerEdit
import uniffi.aitvaras_viewmodels.WorkerState

@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class SubchatTest {
    @get:Rule
    val compose = createComposeRule()

    private val phone = SilentCore()

    private fun chat(id: String, state: ChatState = ChatState.SEEN, parent: String? = null, mode: ChatMode = ChatMode.AUTO, agent: ChatAgent = ChatAgent.CODEX) = ChatSummary(
        id, "p", "Chat $id", "bug", false, "Codex", agent, null, state, false, 1uL, mode, true, null, null, emptyList(), null, parent = parent, model = "m", effort = "high",
    )

    private fun row(chat: ChatSummary, urgency: UInt = 3u, cards: List<TranscriptRow> = emptyList(), proposals: List<ProposalView> = emptyList()) =
        SubchatRow(chat, "Run 12 of 20", urgency, null, cards, emptyList(), proposals)

    /** "mac" and "server", both online, with [chats] on the first. */
    private fun session(vararg chats: ChatSummary): Session {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES")
        for (id in listOf("mac", "server")) phone.remotes[id] = SilentRemote()
        val session = Session(phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null })
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        devices(DeviceLink.ONLINE)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(ProjectRow("p", "P", true, null, null, null, null, null)))))
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(chats.toList())))
        phone.remotes["server"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(emptyList())))
        return session
    }

    private fun chats(device: String, vararg rows: ChatSummary) = phone.remotes[device]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(rows.toList())))

    private fun Session.newSubchat(): NewChat {
        val mac = devices.first()
        startNewSubchat(mac, mac.chat("a")!!)
        return newChat!!
    }

    private fun devices(server: DeviceLink?) = phone.devices.onPatches(listOf(DevicesPatch.Reset(
        listOfNotNull("mac" to DeviceLink.ONLINE, server?.let { "server" to it }).map { (id, link) -> DeviceRow(id, id, true, link, null, false, null, true) },
    )))

    private fun Session.opened(id: String): OpenChat {
        open(devices.first(), id)
        return chat!!
    }

    @Test
    fun theOpenChatFollowsItsSubchatsOnEveryDevice() {
        val session = session(chat("a"))
        val open = session.opened("a")
        phone.remotes["mac"]!!.subchats["a"]!!.onPatches(listOf(SubchatsPatch.Reset(listOf(row(chat("b1", ChatState.RUNNING))))))
        phone.remotes["server"]!!.subchats["a"]!!.onPatches(listOf(SubchatsPatch.Reset(listOf(row(chat("b2", ChatState.NEEDS_YOU), 0u)))))
        assertEquals(listOf("b2", "b1"), open.subchats.rows.map { it.id })
        devices(DeviceLink.OFFLINE)
        assertEquals("Run 12 of 20, server is offline", open.subchats.rows.first().step)
        devices(DeviceLink.UPDATE_NEEDED)
        assertEquals("Run 12 of 20, server needs an update", open.subchats.rows.first().step)
        // No longer paired: nothing of it stays.
        devices(null)
        assertEquals(listOf("b1"), open.subchats.rows.map { it.id })
    }

    @Test
    fun aSubchatThatMovesShowsOnceFromTheDeviceInReach() {
        val rows = Subchats.merged(listOf(PlacedSubchat(null, row(chat("b")), "Laptop is offline"), PlacedSubchat(null, row(chat("b")))))
        assertEquals(listOf<String?>(null), rows.map { it.away })
    }

    @Test
    fun onlyWhatWaitsInASubchatShowsInItsParent() {
        fun question(seq: ULong, waits: Boolean) = TranscriptRow(seq, TranscriptItem.Questions("q$seq", emptyList(), !waits, waits))
        fun proposal(status: String, vararg servers: String) = ProposalView(
            status, 1u, status, false, emptyList(), emptyList(), servers.map { ProposalServerView("s", "s", it, emptyList(), false, false, emptyList(), emptyList(), false, null) },
        )
        val subchat = PlacedSubchat(null, row(chat("b"), 0u, listOf(question(1u, true), question(2u, false)), listOf(proposal("pending"), proposal("approved", "enabled"))))
        assertEquals(listOf("b row 1", "b proposal pending 1"), SubchatCard.waiting(listOf(subchat)).map { it.id })
    }

    @Test
    fun theCardSaysWhoseItIs() {
        assertEquals("Needs you, from the subchat Check the migration: Plan", cardLabel("Plan", true, CardSource(0, "Check the migration") {}))
        assertEquals("Needs you: Plan", cardLabel("Plan", true, null))
        assertEquals("Plan", cardLabel("Plan", false, null))
    }

    @Test
    fun aCardInTheParentAnswersTheSubchatsRequest() {
        val answered = mutableListOf<String>()
        val actions = object : app.aitvaras.android.ui.chat.RowActions by FollowTest.None {
            override fun approve(card: String, forProject: Boolean) {
                answered += "$card $forProject"
            }
        }
        val item = TranscriptItem.Approval("r", "c", "Bash", "", """{"command":"ls"}""", emptyList(), false, null, false, true, null, null)
        compose.setContent {
            CompositionLocalProvider(LocalCardSource provides CardSource(R.drawable.sym_group, "Check the migration") { answered += "opened" }) {
                TranscriptRowView(TranscriptRow(1u, item), { CardInputs() }, actions)
            }
        }
        compose.onNodeWithText("Check the migration").performClick()
        compose.onNodeWithText("Allow once").performClick()
        assertEquals(listOf("opened", "c false"), answered)
    }

    @Test
    fun aDecidedCardSaysHowAndWhere() {
        fun decided(settled: SettledView?) = TranscriptItem.Approval("r", null, "Bash", "make test", "{}", emptyList(), false, null, true, false, null, null, settled = settled)
        val plan = TranscriptItem.Plan("p", Markdown("", emptyList()), true, false, SettledView("Approved on Phone", SettledMark.YES))
        val rows = listOf(decided(SettledView("Allowed on Phone", SettledMark.YES)), decided(SettledView("Denied", SettledMark.NO)), decided(null), plan)
        compose.setContent { Column { for (item in rows) TranscriptRowView(TranscriptRow(1u, item), { CardInputs() }, FollowTest.None) } }
        for (words in listOf("Allowed on Phone: make test", "Denied: make test", "Answered: make test", "Approved on Phone: plan")) compose.onNodeWithText(words).assertExists()
    }

    @Test
    fun aNoteAboutASubchatOpensIt() {
        val opened = mutableListOf<String>()
        val actions = object : app.aitvaras.android.ui.chat.RowActions by FollowTest.None {
            override val openChat: (String) -> Unit = { opened += it }
        }
        compose.setContent { TranscriptRowView(TranscriptRow(1u, TranscriptItem.Conversation("m", "Check the migration finished", "Done", false, "b")), { CardInputs() }, actions) }
        compose.onNodeWithText("Open").performClick()
        assertEquals(listOf("b"), opened)
    }

    // Starting.

    private fun choice(device: String, agent: ChatAgent, model: String, effort: String) = WorkerChoice(device, device, agent, model, effort, worktrees = false, online = true)

    @Test
    fun anotherDeviceKeepsTheModelWhereItHasIt() {
        val choices = listOf(
            choice("a", ChatAgent.CLAUDE_CODE, "big", "low"), choice("a", ChatAgent.CLAUDE_CODE, "big", "high"), choice("a", ChatAgent.CODEX, "c", "low"),
            choice("b", ChatAgent.CODEX, "c", "low"), choice("b", ChatAgent.CLAUDE_CODE, "small", "low"), choice("b", ChatAgent.CLAUDE_CODE, "big", "high"),
            choice("c", ChatAgent.CODEX, "c", "high"),
        )
        val picks = StartPicks(choices)
        assertEquals(listOf(0, 3, 6), picks.devices)
        assertEquals(1, picks.index("a", ChatAgent.CLAUDE_CODE, null, "big", "high"))
        assertEquals("an effort that isn't offered", 0, picks.index("a", ChatAgent.CLAUDE_CODE, null, "big", "max"))
        assertEquals("the agent alone", 2, picks.index("a", ChatAgent.CODEX, null, null, "high"))
        assertNull("only the other device has it", picks.index("a", ChatAgent.CLAUDE_CODE, null, "small", "low"))
        assertEquals(listOf(5, 5, 6, 6, 0, 0), listOf(picks.move(1, "b"), picks.move(0, "b"), picks.move(2, "c"), picks.move(0, "c"), picks.move(0, "gone"), picks.move(99, "b")))
    }

    /** The card's sheet is the composer's, and offers only what can run. */
    @Test
    fun theCardsSheetOffersOnlyWhatCanRun() {
        fun model(id: String, name: String) = ChatModel(id, name, "", listOf("low", "high", "max"), "high", isDefault = false, more = false)
        val account = AgentAccount("claude", ChatAgent.CLAUDE_CODE, "Claude Code", "", SignInState.SIGNED_IN, null, null, listOf(model("opus-5-6", "Opus 5.6"), model("opus-5", "Opus 5")), null)
        val choices = listOf("opus-5-6" to "low", "opus-5-6" to "high", "new" to "low").map { (model, effort) -> choice("a", ChatAgent.CLAUDE_CODE, model, effort) }
        val servers = listOf(modelServer(serverModel("qwen"), serverModel("other")))
        val offer = StartOffer.of(choices, listOf(account, account.copy(id = "claude@work")), servers)
        assertEquals("no agent and no local model that can't run", listOf(ChatAgent.CLAUDE_CODE), offer.agents)
        assertEquals(emptyList<Any>(), offer.servers)
        val models = offer.accounts.single().models
        assertEquals("one this phone doesn't know goes by its id", listOf("Opus 5.6" to listOf("low", "high"), "new" to listOf("low")), models.map { it.name to it.efforts })
        // A sensitive chat: only its local models.
        val local = StartOffer.of(listOf(choice("a", ChatAgent.PI, "server/qwen", "")), listOf(account), servers)
        assertEquals(listOf(ChatAgent.PI) to listOf("qwen"), local.agents to local.servers!!.single().models.map { it.id })
    }

    /** Each account has its own row and models, and a pick stays on it (D47). */
    @Test
    fun theCardsSheetHasARowPerAccount() {
        fun own(account: String?, name: String?, model: String, effort: String = "low") = choice("a", ChatAgent.CLAUDE_CODE, model, effort).copy(account = account, accountName = name)
        fun account(id: String, title: String) = AgentAccount(id, ChatAgent.CLAUDE_CODE, title, "", SignInState.SIGNED_IN, null, null, emptyList(), null)
        // The parent's account comes first; this phone doesn't know the last one.
        val choices = listOf(
            own("claude@work", "Work", "big"), own("claude@work", "Work", "big", "high"), own("claude", "Main account", "big"),
            own("claude", "Main account", "small"), own("claude@new", "New", "big"),
        )
        val known = listOf(account("claude", "Claude Code"), account("claude@work", "Claude Code (Work)"))
        val offer = StartOffer.of(choices, known, null)
        assertEquals(listOf("claude@work", "claude", "claude@new"), offer.accounts.map { it.id })
        assertEquals(listOf("Claude Code (Work)", "Claude Code", "Claude Code (New)"), offer.accounts.map { it.title })
        assertEquals(listOf(listOf("big"), listOf("big", "small"), listOf("big")), offer.accounts.map { row -> row.models.map { it.id } })
        assertTrue("a row for each", AccountChoice(offer.accounts, "claude@work").tiles)

        val picks = StartPicks(choices)
        fun index(account: String?, model: String?, effort: String = "low") = picks.index("a", ChatAgent.CLAUDE_CODE, account, model, effort)
        assertEquals(1, index("claude@work", "big", "high"))
        assertEquals("the main account, with an effort it has", 2, index("claude", "big", "high"))
        assertEquals(4, index("claude@new", "big"))
        assertNull("only the main account has it", index("claude@work", "small"))

        // Another device: the account of the same name, else its first one.
        val there = listOf(own("claude", "Work", "big"), own("claude@q", "private", "big")).map { it.copy(device = "b") }
        assertEquals(2, StartPicks(listOf(own("claude@p", "Private", "big")) + there).move(0, "b"))
        assertEquals(1, StartPicks(listOf(own("claude@p", "Team", "big")) + there).move(0, "b"))

        // An older device names no account: it takes its first one.
        val old = own(null, null, "big")
        assertEquals("claude", StartOffer.accountOf(old, known))
        assertEquals(listOf("claude"), StartOffer.of(listOf(old), known, null).accounts.map { it.id })
        assertEquals(0, StartPicks(listOf(old)).index("a", ChatAgent.CLAUDE_CODE, "claude", "big", "low"))
    }

    /** The user picks another account in the sheet: Start is for that one, and the card says so. */
    @Test
    fun anotherAccountPickedOnTheCardIsTheOneThatStarts() {
        val decided = mutableListOf<WorkerEdit?>()
        val work = choice("a", ChatAgent.CODEX, "c", "low").copy(account = "codex", accountName = "Work")
        val private = work.copy(account = "codex@b2", accountName = "Private", accountNote = "This chat runs on “Work”, the subchat on “Private”.")
        val card = WorkerCard("s", "a", "p", "Because", listOf(work, private), WorkerEdit("Check it", 0u, ChatMode.ASK, false), WorkerState.DRAFT, false)
        compose.setContent { WorkerStart(card, null, { null }, {}) { decided += it } }
        compose.onNodeWithText(private.accountNote!!).assertDoesNotExist()
        compose.onNodeWithContentDescription("Codex (Work)", substring = true).performClick()
        compose.onNodeWithText("Codex (Private)").performClick()
        compose.onNodeWithText(private.accountNote!!).assertExists()
        compose.onNodeWithText("Start").performClick()
        assertEquals(listOf(1u), decided.map { it!!.choice })
    }

    @Test
    fun theCardStartsExactlyWhatTheUserLeftInIt() {
        val decided = mutableListOf<WorkerEdit?>()
        val card = WorkerCard(
            "s", "a", "p", "Because", listOf(choice("a", ChatAgent.CODEX, "c", "low"), choice("a", ChatAgent.CODEX, "c", "high")), WorkerEdit("Check it", 0u, ChatMode.ASK, false), WorkerState.DRAFT, false,
        )
        compose.setContent { WorkerStart(card, null, { null }, {}) { decided += it } }
        val brief = compose.onNodeWithContentDescription("What the subchat should do")
        brief.performTextReplacement(" ")
        compose.onNodeWithText("Start").assertIsNotEnabled()
        // More than the core takes, in bytes.
        brief.performTextReplacement("ä".repeat(4097))
        compose.onNodeWithText("Start").assertIsNotEnabled()
        brief.performTextReplacement("Check both")
        compose.onNodeWithContentDescription("Codex, c, Low").performClick()
        compose.onNodeWithText("High").performClick()
        assertTrue(decided.isEmpty())
        compose.onNodeWithText("Start").assertIsEnabled().performClick()
        assertEquals(listOf<WorkerEdit?>(WorkerEdit("Check both", 1u, ChatMode.ASK, false)), decided)
    }

    @Test
    fun aNewSubchatRunsAsItsParentButNeverInFullAccess() {
        val session = session(chat("a", mode = ChatMode.FULL_ACCESS))
        val mac = session.devices.first()
        session.opened("a")
        session.startNewSubchat(mac, mac.chat("a")!!)
        assertNull(session.chat)
        val new = session.newChat!!
        new.draft = "Check the migration"
        new.choose(ChatMode.FULL_ACCESS)
        assertEquals(ChatMode.AUTO, new.mode)
        // Kept as its own draft, not as the project's.
        assertEquals("Check the migration", session.drafts[DraftPlace.NewSubchat("a")].text)
        // Its parent goes back to Ask meanwhile.
        phone.remotes["mac"]!!.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(chat("a", mode = ChatMode.ASK)))))
        assertEquals(ChatMode.ASK, new.mode)
        new.start()
        val remote = phone.remotes["mac"]!!
        assertEquals(listOf("a"), remote.parents)
        assertEquals("m" to ChatMode.ASK, remote.started.single().let { it.model to it.mode })
        remote.starts.complete("b")
        assertEquals("b", session.chat?.id)
        assertEquals("", session.drafts[DraftPlace.NewSubchat("a")].text)
        assertTrue("its settings are for its own task", phone.remembered.isEmpty())
    }

    @Test
    fun backFromANewSubchatLeadsToItsParent() {
        val session = session(chat("a"))
        val mac = session.devices.first()
        session.opened("a")
        session.startNewSubchat(mac, mac.chat("a")!!)
        session.backFromNewChat()
        assertEquals("a", session.chat?.id)
        assertNull(session.newChat)
        // From the list, back is the list.
        session.closeChat()
        session.startNewSubchat(mac, mac.chat("a")!!)
        session.backFromNewChat()
        assertNull(session.chat)
    }

    @Test
    fun modesAboveTheParentsSayWhy() {
        val limit = ModeLimit.of(chat("b", parent = "a").copy(modeLimit = ChatMode.ASK))!!
        assertEquals(listOf(true, false, false), ChatMode.entries.map(limit::allows))
        assertEquals("The parent chat is in Ask", limit.reason)
        assertNull(ModeLimit.of(chat("a")))
    }

    @Test
    fun stopAllNamesTheDevicesItMissed() {
        val session = session(chat("a"))
        session.stopAll(session.devices.first(), "a")
        assertNull(session.lastError)
        phone.remotes["mac"]!!.unreached = listOf("Home server", "Laptop")
        session.stopAll(session.devices.first(), "a")
        assertEquals("Couldn't reach Home server and Laptop. Subchats there may still run.", session.lastError)
    }

    @Test
    fun aChatThatIsNowhereSaysSo() {
        val session = session(chat("a"))
        session.openChat("gone")
        assertNull(session.chat)
        assertEquals("That chat isn't on this phone, and its device can't be reached.", session.lastError)
    }

    @Test
    fun foldedChatsAreKeptOnThisPhone() {
        val kept = RuntimeEnvironment.getApplication().getSharedPreferences("test", 0)
        ChatSet(kept, "k").toggle("a")
        assertTrue("a" in ChatSet(kept, "k"))
        val set = ChatSet(kept, "k").apply { toggle("a") }
        assertTrue("a" !in ChatSet(kept, "k"))
        for (n in 0 until ChatSet.KEPT + 5) set.toggle("c$n")
        assertEquals(ChatSet.KEPT, set.ids.size)
        assertTrue("c0" !in set)
    }

    /** Held and moved, a heading changes places; held only, it opens the menu; a tap folds the box. */
    @Test
    fun projectsAreDraggedIntoAnotherOrder() {
        val session = session(chat("a"))
        fun project(id: String, name: String, general: Boolean = false) = ProjectRow(id, name, general, null, null, null, null, null)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project("p", "General", true), project("x", "Garden"), project("y", "Thesis"), project("z", "Archive")))))
        compose.setContent { CompositionLocalProvider(LocalDock provides DockState()) { ChatsScreen(session) } }
        fun top(name: String) = compose.onNodeWithText(name).fetchSemanticsNode().positionInRoot.y
        fun drag(name: String, onto: String) {
            val by = top(onto) - top(name)
            compose.onNodeWithText(name).performTouchInput {
                down(center)
                advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
                repeat(4) { moveBy(Offset(0f, by / 4)) }
                up()
            }
            compose.waitForIdle()
        }
        drag("Garden", "Archive")
        drag("Archive", "Garden")
        drag("Thesis", "General")
        assertEquals(listOf("x" to "z", "z" to "x", "y" to "p"), phone.moved)
        drag("General", "Archive")
        assertEquals("General stays first", 3, phone.moved.size)
        compose.onNodeWithText("Project settings").assertExists()
    }

    @Test
    fun aHeadingHeldOpensItsMenuWithMoveUpAndDown() {
        val session = session(chat("a"))
        fun project(id: String, name: String, general: Boolean = false) = ProjectRow(id, name, general, null, null, null, null, null)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(project("p", "General", true), project("x", "Garden"), project("y", "Thesis")))))
        compose.setContent { CompositionLocalProvider(LocalDock provides DockState()) { ChatsScreen(session) } }
        compose.onNodeWithText("Garden").performTouchInput { longClick() }
        compose.onNodeWithText("Move up").assertDoesNotExist()
        compose.onNodeWithText("Move down").performClick()
        compose.waitForIdle()
        assertEquals(listOf("x" to "y"), phone.moved)
    }

    /** While a parent moves, both devices list it: its subchats show once, and the list doesn't crash. */
    @Test
    fun aParentOnTwoDevicesShowsItsSubchatsOnce() {
        val session = session(chat("a"), chat("b", parent = "a"))
        compose.setContent { CompositionLocalProvider(LocalDock provides DockState()) { ChatsScreen(session) } }
        compose.waitForIdle()
        chats("server", chat("a"))
        compose.waitForIdle()
        val rows = chatFolders(session.projects.rows, session.allChats).flatMap { it.all }.flatMap { listOf(it.row) + it.subchats }
        assertEquals(1, rows.count { it.chat.id == "b" })
        assertEquals(rows.distinctBy { it.device to it.chat.id }, rows)
    }

    /** Android ends the app: text for a local model must not go to the parent's cloud agent. */
    @Test
    fun whatWasPickedForASubchatSurvivesTheEndOfTheApp() {
        val before = session(chat("a", agent = ChatAgent.CLAUDE_CODE))
        before.newSubchat().run {
            chooseLocal("server/a")
            choose(ChatMode.ASK)
            draft = "Private notes"
        }
        before.leaveNewChat()
        before.drafts.flush()
        val after = session(chat("a", agent = ChatAgent.CLAUDE_CODE))
        runBlocking { after.drafts.load() }
        val new = after.newSubchat()
        assertEquals("Private notes", new.draft)
        new.start()
        val started = phone.remotes["mac"]!!.started.single()
        assertEquals(Triple(ChatAgent.PI, "server/a", ChatMode.ASK), Triple(started.agent, started.model, started.mode))
    }

    /** The same where the local model was the parent's and nothing was picked. */
    @Test
    fun textUnderALocalParentStaysOnItsModel() {
        val local = chat("a", agent = ChatAgent.PI).copy(model = "server/a")
        val before = session(local)
        before.newSubchat().draft = "Private notes"
        before.leaveNewChat()
        before.drafts.flush()
        val after = session(chat("a", agent = ChatAgent.CLAUDE_CODE))
        runBlocking { after.drafts.load() }
        assertEquals(ChatAgent.PI to "server/a", after.newSubchat().let { it.agent to it.model })
    }

    @Test
    fun theNextSubchatStartsAsItsParentAgain() {
        val session = session(chat("a", agent = ChatAgent.CLAUDE_CODE))
        session.newSubchat().run {
            choose(ChatAgent.CODEX)
            choose(ChatMode.ASK)
            draft = "One"
            start()
        }
        phone.remotes["mac"]!!.starts.complete("b")
        val next = session.newSubchat()
        assertEquals("", next.draft)
        assertEquals(ChatAgent.CLAUDE_CODE to ChatMode.AUTO, next.agent to next.mode)
        // Nothing was written, so it follows its parent.
        session.backFromNewChat()
        chats("mac", chat("a", agent = ChatAgent.PI).copy(model = "server/a"))
        assertEquals(ChatAgent.PI, session.newSubchat().agent)
    }

    @Test
    fun aDeviceThatDoesntLetThisPhoneInShowsNoCards() {
        val session = session(chat("a"))
        val question = TranscriptRow(1uL, TranscriptItem.Questions("q", emptyList(), false, true))
        fun cards() = SubchatCard.waiting(listOf(PlacedSubchat(session.devices.first(), row(chat("b", ChatState.NEEDS_YOU), 0u, listOf(question)))))
        assertEquals(1, cards().size)
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "mac", true, DeviceLink.ONLINE, null, false, null, false)))))
        assertEquals(0, cards().size)
    }
}
