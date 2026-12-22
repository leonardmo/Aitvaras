package app.aitvaras.android.ui.chats

import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ProjectRow

data class DeviceChats(val id: String, val name: String, val chats: List<ChatSummary>)

data class ChatOnDevice(val device: String, val deviceName: String, val chat: ChatSummary)

data class ChatFolder(val id: String, val name: String, val chats: List<ChatOnDevice>) {
    /** What a closed folder shows: needs you, failed, running, finished. */
    val loudest: ChatState?
        get() = LOUDNESS.firstOrNull { state -> chats.any { it.chat.state == state } }

    /** The five most recent, plus every running or waiting one, in the list's order. */
    val recent: List<ChatOnDevice>
        get() = chats.filterIndexed { index, row -> index < RECENT || row.chat.state == ChatState.RUNNING || row.chat.state == ChatState.NEEDS_YOU }

    private companion object {
        const val RECENT = 5
        val LOUDNESS = listOf(ChatState.NEEDS_YOU, ChatState.FAILED, ChatState.RUNNING, ChatState.FINISHED)
    }
}

/**
 * Every device's chats in their projects, newest first. Projects are the
 * same on all devices; a chat whose project hasn't synced yet is still shown.
 */
fun chatFolders(projects: List<ProjectRow>, devices: List<DeviceChats>): List<ChatFolder> {
    val chats = devices.flatMap { device ->
        device.chats.filterNot { it.archived }.map { ChatOnDevice(device.id, device.name, it) }
    }.sortedByDescending { it.chat.updatedMs }.groupBy { it.chat.projectId }
    val known = projects.map { ChatFolder(it.id, it.name, chats[it.id].orEmpty()) }
    val waiting = (chats.keys - projects.map { it.id }.toSet()).map { ChatFolder(it, "New project", chats.getValue(it)) }
    return known + waiting
}
