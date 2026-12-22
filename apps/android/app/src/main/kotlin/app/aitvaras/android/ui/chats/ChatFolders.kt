package app.aitvaras.android.ui.chats

import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.ProjectRow

data class DeviceChats(val id: String, val name: String, val chats: List<ChatSummary>, val online: Boolean = true)

/** A chat in the list. A [copy] is read from this phone, because its device can't show it now. */
data class ChatOnDevice(val device: String, val deviceName: String, val chat: ChatSummary, val copy: Boolean = false, val online: Boolean = true)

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
 * One row per chat, newest first: an online device's row wins; else the copy
 * kept on this phone, also over an offline device's last known row.
 */
fun mergedChats(devices: List<DeviceChats>, copies: List<MirroredChat>): List<ChatOnDevice> {
    val live = devices.flatMap { device -> device.chats.map { ChatOnDevice(device.id, device.name, it, online = device.online) } }
    val shownLive = live.filter { it.online }.map { it.chat.id }.toSet()
    val copied = copies.map { it.chat.id }.toSet()
    val names = devices.associate { it.id to it.name }
    val online = devices.filter { it.online }.map { it.id }.toSet()
    return (
        live.filter { it.online || it.chat.id !in copied } +
            copies.filter { it.chat.id !in shownLive }.map {
                val name = it.ownerName.ifEmpty { names[it.owner] ?: "Another device" }
                ChatOnDevice(it.owner, name, it.chat, copy = true, online = it.owner in online)
            }
        ).sortedByDescending { it.chat.updatedMs }
}

/** Every chat in its project. One whose project isn't known here is still shown, under no project. */
fun chatFolders(projects: List<ProjectRow>, chats: List<ChatOnDevice>): List<ChatFolder> {
    val inProject = chats.groupBy { it.chat.projectId }
    val known = projects.map { it.id }.toSet()
    val unfiled = chats.filter { it.chat.projectId !in known }
    return projects.map { ChatFolder(it.id, it.name, inProject[it.id].orEmpty()) } +
        if (unfiled.isEmpty()) emptyList() else listOf(ChatFolder("", "Chats without a project", unfiled))
}
