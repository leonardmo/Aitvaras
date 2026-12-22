package app.aitvaras.android

import app.aitvaras.android.ui.chats.DeviceChats
import app.aitvaras.android.ui.chats.chatFolders
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ProjectRow

class ChatFoldersTest {
    private fun project(id: String) = ProjectRow(
        id = id, name = "Project $id", isGeneral = false, folder = null, mode = null, storage = null, runsOn = null, mirrors = null,
    )

    private fun chat(id: String, project: String, at: ULong, state: ChatState = ChatState.SEEN, archived: Boolean = false) = ChatSummary(
        id = id, projectId = project, title = "Chat $id", glyph = "chat", archived = archived, agentTitle = "Claude Code",
        state = state, unseen = false, updatedMs = at, mode = ChatMode.ASK, sandboxed = true,
        continuedFrom = null, continuedAs = emptyList(), worktree = null,
    )

    @Test
    fun chatsOfEveryDeviceShareTheirProjectNewestFirst() {
        val folders = chatFolders(
            listOf(project("a"), project("b")),
            listOf(
                DeviceChats("mac", "Mac", listOf(chat("1", "a", 10u), chat("2", "a", 30u, archived = true))),
                DeviceChats("server", "Server", listOf(chat("3", "a", 20u))),
            ),
        )
        assertEquals(listOf("3", "1"), folders[0].chats.map { it.chat.id })
        assertEquals(listOf("Server", "Mac"), folders[0].chats.map { it.deviceName })
        assertEquals(emptyList<Any>(), folders[1].chats)
    }

    @Test
    fun aChatWhoseProjectHasNotSyncedYetIsStillShown() {
        val folders = chatFolders(emptyList(), listOf(DeviceChats("mac", "Mac", listOf(chat("1", "unknown", 1u)))))
        assertEquals(listOf("1"), folders.single().chats.map { it.chat.id })
    }

    @Test
    fun aClosedFolderShowsTheLoudestState() {
        fun loudest(vararg states: ChatState) = chatFolders(
            listOf(project("a")),
            listOf(DeviceChats("mac", "Mac", states.mapIndexed { i, state -> chat("$i", "a", i.toULong(), state) })),
        ).single().loudest
        assertEquals(ChatState.NEEDS_YOU, loudest(ChatState.RUNNING, ChatState.NEEDS_YOU, ChatState.FAILED))
        assertEquals(ChatState.FAILED, loudest(ChatState.FINISHED, ChatState.RUNNING, ChatState.FAILED))
        assertNull(loudest(ChatState.SEEN, ChatState.STOPPED))
    }

    @Test
    fun recentShowsFiveChatsAndEveryOneThatRunsOrWaits() {
        val chats = (1..8).map { chat("$it", "a", (100 - it).toULong(), if (it == 7) ChatState.NEEDS_YOU else ChatState.SEEN) }
        val folder = chatFolders(listOf(project("a")), listOf(DeviceChats("mac", "Mac", chats))).single()
        assertEquals(listOf("1", "2", "3", "4", "5", "7"), folder.recent.map { it.chat.id })
    }
}
