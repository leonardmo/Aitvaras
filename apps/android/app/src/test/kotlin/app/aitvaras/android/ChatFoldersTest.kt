package app.aitvaras.android

import app.aitvaras.android.ui.chats.ChatChange
import app.aitvaras.android.ui.chats.ChatOnDevice
import app.aitvaras.android.ui.chats.DeviceChats
import app.aitvaras.android.ui.chats.Reach
import app.aitvaras.android.ui.chats.byUse
import app.aitvaras.android.ui.chats.chatFolders
import app.aitvaras.android.ui.chats.fullAccess
import app.aitvaras.android.ui.chats.line
import app.aitvaras.android.ui.chats.mergedChats
import app.aitvaras.android.ui.chats.now
import app.aitvaras.android.ui.chats.waitsWith
import app.aitvaras.tokens.AitvarasGlyph
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatSignal
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStatus
import uniffi.aitvaras_viewmodels.ProjectStatusKind
import uniffi.aitvaras_viewmodels.StuckKind

class ChatFoldersTest {
    private fun project(id: String) = ProjectRow(
        id = id, name = "Project $id", isGeneral = false, folder = null, mode = null, storage = null, runsOn = null, mirrors = null,
    )

    private fun chat(id: String, project: String, at: ULong, state: ChatState = ChatState.SEEN) = ChatSummary(
        id = id, projectId = project, title = "Chat $id", glyph = "chat", archived = false, agentTitle = "Claude Code",
        state = state, unseen = false, updatedMs = at, mode = ChatMode.ASK, sandboxed = true,
        continuedFrom = null, continuedAs = emptyList(), worktree = null,
    )

    private fun folders(projects: List<ProjectRow>, vararg devices: DeviceChats) = chatFolders(projects, mergedChats(devices.toList(), emptyList()))

    private fun copy(id: String, owner: String, name: String = "") = MirroredChat(chat(id, "a", 5u), owner, name, null)

    @Test
    fun aCopyStandsInOnlyWhileItsDeviceCannotShowTheChat() {
        val chats = listOf(chat("1", "a", 10u))
        val online = mergedChats(listOf(DeviceChats("mac", "Mac", chats)), listOf(copy("1", "mac")))
        assertEquals(listOf(false), online.map { it.copy })
        val away = mergedChats(listOf(DeviceChats("mac", "Mac", chats, reach = Reach.OFFLINE)), listOf(copy("1", "mac")))
        assertEquals(listOf(true to false), away.map { it.copy to it.online })
        assertEquals("Mac", away.single().deviceName)
        // Its last known row stays when there is no copy.
        val none = mergedChats(listOf(DeviceChats("mac", "Mac", chats, reach = Reach.OFFLINE)), emptyList())
        assertEquals(listOf(false to false), none.map { it.copy to it.online })
    }

    /** A chat's menu stays open while its row changes, so it asks for the row as it is. */
    @Test
    fun aHeldRowIsReadAsItIsNow() {
        fun rows(state: ChatState) = mergedChats(listOf(DeviceChats("mac", "Mac", listOf(chat("1", "a", 10u, state), chat("2", "a", 5u)))), emptyList())
        val held = rows(ChatState.SEEN).first()
        assertEquals(ChatState.RUNNING, rows(ChatState.RUNNING).now(held).chat.state)
        assertEquals(held, emptyList<ChatOnDevice>().now(held))
    }

    /**
     * The Mac is online and runs a chat with a card waiting. Then it takes back "May use this device": it ends this
     * phone's screens, so the last rows it sent stay here and never change again (#464).
     */
    @Test
    fun aDeviceThatTookItsPermissionBackCountsAsAway() {
        assertEquals(Reach.CURRENT, Reach.of(DeviceLink.ONLINE, true))
        assertEquals(Reach.CURRENT, Reach.of(DeviceLink.ONLINE, null))
        assertEquals(Reach.NOT_ALLOWED, Reach.of(DeviceLink.ONLINE, false))
        assertEquals(Reach.OFFLINE, Reach.of(DeviceLink.OFFLINE, false))
        assertEquals(Reach.OFFLINE, Reach.of(DeviceLink.UPDATE_NEEDED, true))

        // Its running chat's row gives way to the copy, or stays as the last-known row: the same as for an offline device.
        val running = listOf(chat("1", "a", 10u, ChatState.RUNNING))
        val withdrawn = DeviceChats("mac", "Mac", running, Reach.of(DeviceLink.ONLINE, false))
        assertEquals(listOf(true to false), mergedChats(listOf(withdrawn), listOf(copy("1", "mac"))).map { it.copy to it.online })
        assertEquals(listOf(false to false), mergedChats(listOf(withdrawn), emptyList()).map { it.copy to it.online })
        // With the permission back, the live row is.
        val allowed = DeviceChats("mac", "Mac", running, Reach.of(DeviceLink.ONLINE, true))
        assertEquals(listOf(false to true), mergedChats(listOf(allowed), listOf(copy("1", "mac"))).map { it.copy to it.online })

        // Its waiting cards are gone, and back with the permission.
        val card = ApprovalCardView(
            id = "c", title = "Write a file", summary = "notes.txt", detail = "", projectName = null, canAllowForProject = true,
            conversation = false, createdMs = 0uL, chat = "1",
        )
        assertEquals(emptyList<ApprovalCardView>(), Reach.waiting(listOf(card), mayUse = false))
        assertEquals(listOf(card), Reach.waiting(listOf(card), mayUse = true))
        assertEquals(listOf(card), Reach.waiting(listOf(card), mayUse = null))

        // The row says why it is grey, and not that the device is offline.
        assertEquals("Mac doesn't allow this phone", mergedChats(listOf(withdrawn), emptyList()).single().line)
        assertEquals("Running on Mac", mergedChats(listOf(allowed), emptyList()).single().line)
        val offline = DeviceChats("mac", "Mac", running, Reach.of(DeviceLink.OFFLINE, false))
        assertEquals("Mac is offline", mergedChats(listOf(offline), emptyList()).single().line)
    }

    @Test
    fun theStartPageOffersTheProjectUsedLastFirst() {
        val chats = mergedChats(listOf(DeviceChats("mac", "Mac", listOf(chat("1", "a", 10u), chat("2", "c", 30u), chat("3", "a", 20u)))), emptyList())
        assertEquals(listOf("c", "a", "b", "d"), byUse(listOf("a", "b", "c", "d").map(::project), chats).map { it.id })
    }

    @Test
    fun aCopyOfADeviceThisPhoneIsNotPairedWithNamesItsOwner() {
        assertEquals(listOf("Laptop", "Another device"), mergedChats(emptyList(), listOf(copy("1", "x", "Laptop"), copy("2", "y"))).map { it.deviceName })
    }

    @Test
    fun chatsOfEveryDeviceShareTheirProjectNewestFirst() {
        val folders = folders(
            listOf(project("a"), project("b")),
            DeviceChats("mac", "Mac", listOf(chat("1", "a", 10u))),
            DeviceChats("server", "Server", listOf(chat("3", "a", 20u))),
        )
        assertEquals(listOf("3", "1"), folders[0].chats.map { it.chat.id })
        assertEquals(listOf("Server", "Mac"), folders[0].chats.map { it.deviceName })
        assertEquals(emptyList<Any>(), folders[1].chats)
    }

    @Test
    fun aChatWhoseProjectHasNotSyncedYetIsStillShown() {
        val folders = folders(emptyList(), DeviceChats("mac", "Mac", listOf(chat("1", "unknown", 1u))))
        assertEquals(listOf("1"), folders.single().chats.map { it.chat.id })
    }

    /** The core's answer is checked in the core; here, what it is asked about. */
    @Test
    fun aHeadingCountsAndAsksTheCoreAboutWhatIsSoNow() {
        fun folder(vararg chats: ChatSummary, reach: Reach = Reach.CURRENT) = folders(listOf(project("a")), DeviceChats("mac", "Mac", chats.toList(), reach)).single()
        val stuck = chat("2", "a", 2u, ChatState.RUNNING).copy(stuck = StuckKind.NETWORK)
        val proposal = chat("3", "a", 3u).copy(proposalWaits = true)
        val failed = chat("4", "a", 4u, ChatState.FAILED).copy(archived = true)
        val busy = folder(chat("1", "a", 1u, ChatState.RUNNING), stuck, proposal, failed)
        assertEquals(2 to 1, busy.running to busy.waiting)
        assertEquals(listOf("Needs you on Mac", "Not responding on Mac", "Running on Mac"), busy.chats.map { it.line })
        val says = ProjectStatus(ProjectStatusKind.NEEDS_YOU, "1 chat needs you")
        var asked = emptyList<ChatSignal>()
        assertEquals(says, busy.status { asked = it; says })
        assertEquals(listOf(ChatSignal(ChatState.SEEN, true, false), ChatSignal(ChatState.RUNNING, false, true), ChatSignal(ChatState.RUNNING, false, false)), asked)
        // What a device sent last, or a copy, may have passed since: the core isn't even asked.
        val copied = chatFolders(listOf(project("a")), mergedChats(emptyList(), listOf(MirroredChat(stuck, "mac", "Mac", null)))).single()
        for (past in listOf(folder(chat("1", "a", 1u, ChatState.RUNNING), proposal, reach = Reach.OFFLINE), folder(proposal, reach = Reach.NOT_ALLOWED), copied, folder(failed), folder())) {
            assertEquals(0 to 0, past.running to past.waiting)
            assertNull(past.status { says })
        }
    }

    @Test
    fun archivedChatsStandApart() {
        val chats = listOf(chat("1", "a", 1u), chat("2", "a", 2u).copy(archived = true), chat("3", "gone", 3u).copy(archived = true))
        val (known, unfiled) = folders(listOf(project("a")), DeviceChats("mac", "Mac", chats))
        assertEquals(listOf("1") to listOf("2"), known.all.map { it.row.chat.id } to known.archived.map { it.chat.id })
        assertEquals("Chats without a project", unfiled.name)
        assertEquals(emptyList<String>() to listOf("3"), unfiled.chats.map { it.chat.id } to unfiled.archived.map { it.chat.id })
    }

    /** The menu greys what the chat's device would refuse (moves.rs, service.rs). */
    @Test
    fun theMenuFollowsTheChatsState() {
        fun open(state: ChatState) = ChatChange.entries.filter { chat("1", "a", 1u, state).waitsWith(it) == null }.toSet()
        val all = ChatChange.entries.toSet()
        for (state in listOf(ChatState.SEEN, ChatState.FINISHED, ChatState.FAILED, ChatState.STOPPED)) assertEquals("$state", all, open(state))
        assertEquals("a move waits for the turn", all - ChatChange.CloudModels - ChatChange.StartsByItself - ChatChange.Archive - ChatChange.Review, open(ChatState.RUNNING))
        assertEquals("a card must be answered first", all - ChatChange.CloudModels - ChatChange.StartsByItself - ChatChange.Archive - ChatChange.Review - ChatChange.Move, open(ChatState.NEEDS_YOU))
        assertEquals(emptySet<ChatChange>(), open(ChatState.MOVING))
    }

    @Test
    fun fullAccessSaysUntilWhen() {
        val chat = chat("1", "a", 1u).copy(mode = ChatMode.FULL_ACCESS)
        assertEquals("Full access until at 5", chat.copy(fullAccessEndsMs = 5uL).fullAccess { "at $it" })
        assertEquals("Full access, no time limit", chat.copy(fullAccessOpen = true, fullAccessEndsMs = 5uL).fullAccess { "at $it" })
        assertEquals("Full access, no time limit", chat.fullAccess { "at $it" })
    }

    @Test
    fun aProjectShowsItsIconAndAFolderWhenThatIsntKnown() {
        val icons = listOf("trip", "", "from-a-newer-version").map { folders(listOf(project("a").copy(glyph = it))).single().glyph }
        assertEquals(listOf(AitvarasGlyph.Trip, AitvarasGlyph.Folder, AitvarasGlyph.Folder), icons)
    }

    @Test
    fun recentShowsFiveChatsAndEveryOneThatRunsOrWaits() {
        val chats = (1..8).map { chat("$it", "a", (100 - it).toULong(), if (it == 7) ChatState.NEEDS_YOU else ChatState.SEEN) }
        val folder = folders(listOf(project("a")), DeviceChats("mac", "Mac", chats)).single()
        assertEquals(listOf("1", "2", "3", "4", "5", "7"), folder.recent.map { it.row.chat.id })
        // An open proposal waits too, whatever the turn does.
        val proposal = chats.map { it.copy(state = ChatState.SEEN, proposalWaits = it.id == "8") }
        val asking = folders(listOf(project("a")), DeviceChats("mac", "Mac", proposal)).single()
        assertEquals(listOf("1", "2", "3", "4", "5", "8"), asking.recent.map { it.row.chat.id })
    }
}
