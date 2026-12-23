package app.aitvaras.android

import app.aitvaras.android.ui.chats.DeviceChats
import app.aitvaras.android.ui.chats.byUse
import app.aitvaras.android.ui.chats.chatFolders
import app.aitvaras.android.ui.chats.mergedChats
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.ProjectRow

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
        val away = mergedChats(listOf(DeviceChats("mac", "Mac", chats, online = false)), listOf(copy("1", "mac")))
        assertEquals(listOf(true to false), away.map { it.copy to it.online })
        assertEquals("Mac", away.single().deviceName)
        // Its last known row stays when there is no copy.
        val none = mergedChats(listOf(DeviceChats("mac", "Mac", chats, online = false)), emptyList())
        assertEquals(listOf(false to false), none.map { it.copy to it.online })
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

    @Test
    fun aClosedFolderShowsTheLoudestState() {
        fun loudest(vararg states: ChatState) = folders(
            listOf(project("a")), DeviceChats("mac", "Mac", states.mapIndexed { i, state -> chat("$i", "a", i.toULong(), state) }),
        ).single().loudest
        assertEquals(ChatState.NEEDS_YOU, loudest(ChatState.RUNNING, ChatState.NEEDS_YOU, ChatState.FAILED))
        assertEquals(ChatState.FAILED, loudest(ChatState.FINISHED, ChatState.RUNNING, ChatState.FAILED))
        assertNull(loudest(ChatState.SEEN, ChatState.STOPPED))
    }

    @Test
    fun recentShowsFiveChatsAndEveryOneThatRunsOrWaits() {
        val chats = (1..8).map { chat("$it", "a", (100 - it).toULong(), if (it == 7) ChatState.NEEDS_YOU else ChatState.SEEN) }
        val folder = folders(listOf(project("a")), DeviceChats("mac", "Mac", chats)).single()
        assertEquals(listOf("1", "2", "3", "4", "5", "7"), folder.recent.map { it.chat.id })
    }
}
