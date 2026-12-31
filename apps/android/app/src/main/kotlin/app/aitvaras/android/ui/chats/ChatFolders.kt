package app.aitvaras.android.ui.chats

import uniffi.aitvaras_viewmodels.ProjectStatusKind
import uniffi.aitvaras_viewmodels.ProjectStatus
import uniffi.aitvaras_viewmodels.SubchatSignal
import uniffi.aitvaras_viewmodels.ChatSignal
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.dot
import app.aitvaras.tokens.AitvarasGlyph
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.ProjectRow

/**
 * How much of a paired device this phone sees now. One that says this phone may not use it (D35) ended this phone's
 * screens when it said so, so its rows here are the last ones it sent, as an offline device's (#464).
 */
enum class Reach {
    CURRENT, NOT_ALLOWED, OFFLINE;

    companion object {
        /**
         * The waiting cards to show of the ones a device sent last. None of a device that doesn't let this phone in,
         * online or not: they can't be answered from here, and nothing says whether they still wait.
         */
        fun waiting(cards: List<ApprovalCardView>, mayUse: Boolean?): List<ApprovalCardView> = if (mayUse == false) emptyList() else cards

        fun of(link: DeviceLink, mayUse: Boolean?) = when {
            link != DeviceLink.ONLINE -> OFFLINE
            mayUse == false -> NOT_ALLOWED
            else -> CURRENT
        }
    }
}

data class DeviceChats(val id: String, val name: String, val chats: List<ChatSummary>, val reach: Reach = Reach.CURRENT, val away: String? = null) {
    /** Its rows are what it shows now. */
    val online get() = reach == Reach.CURRENT
}

/** A chat in the list. A [copy] is read from this phone, because its device can't show it now. */
data class ChatOnDevice(
    val device: String, val deviceName: String, val chat: ChatSummary, val copy: Boolean = false, val online: Boolean = true,
    /** Its device is online but doesn't let this phone in (D35). */
    val notAllowed: Boolean = false,
    /** Why it can't be reached, when that isn't just that it is offline. */
    val away: String? = null,
) {
    /** What it says is so now. */
    val isLive get() = online && !copy
}

private val ChatOnDevice.busy get() = chat.state == ChatState.RUNNING || chat.dot == DotState.NeedsYou

/** A chat in the list with its subchats, the oldest first (shell-and-sidebar.md, "Subchats"). */
data class ChatNode(val row: ChatOnDevice, val subchats: List<ChatOnDevice> = emptyList()) {
    /** One of its subchats runs or waits for the user. */
    val runs get() = subchats.any { it.busy }

    /** What the row shows while its subchats are folded; none when its own status is the most urgent. Only what is so now counts. */
    fun status(folded: (ChatSignal, List<SubchatSignal>) -> ProjectStatus?): ProjectStatus? {
        val live = subchats.filter { it.isLive }
        return if (live.isEmpty()) null else folded(row.chat.signal, live.map { SubchatSignal(it.chat.title, it.chat.signal) })
    }

    companion object {
        /**
         * A subchat whose parent isn't among [chats] stands alone. While a chat moves two devices may list it; its
         * subchats stand under one of its rows, that of their own device where there is one.
         */
        fun tree(chats: List<ChatOnDevice>): List<ChatNode> {
            val known = chats.map { it.chat.id }.toSet()
            val parents = chats.filter { it.chat.parent !in known || it.chat.parent == it.chat.id }.groupBy { it.chat.id }
            fun above(row: ChatOnDevice) = parents[row.chat.parent].takeIf { row.chat.parent != row.chat.id }
            val (below, alone) = chats.partition { above(it) != null }
            val of = below.groupBy { row -> above(row).orEmpty().let { rows -> rows.firstOrNull { it.device == row.device } ?: rows.first() } }
            return alone.map { row -> ChatNode(row, of[row].orEmpty().sortedBy { it.chat.id }) }
        }
    }
}

val ChatSummary.signal get() = ChatSignal(state, proposalWaits, stuck != null)

val ProjectStatusKind.dot
    get() = when (this) {
        ProjectStatusKind.NEEDS_YOU -> DotState.NeedsYou
        ProjectStatusKind.FAILED -> DotState.Failed
        ProjectStatusKind.STUCK -> DotState.Stuck
        ProjectStatusKind.RUNNING -> DotState.Running
        ProjectStatusKind.FINISHED -> DotState.Finished
    }

data class ChatFolder(
    val id: String, val name: String, val chats: List<ChatOnDevice>, val glyph: AitvarasGlyph = AitvarasGlyph.Folder, val archived: List<ChatOnDevice> = emptyList(),
) {
    /** The chats that run or wait, beside the project's name. What a copy says may have passed since. */
    val running get() = count(DotState.Running) + count(DotState.Stuck)
    val waiting get() = count(DotState.NeedsYou)

    private fun count(dot: DotState) = chats.count { it.isLive && it.chat.dot == dot }

    /** What a closed box shows at its icon. Only what is so now counts. */
    fun status(project: (List<ChatSignal>) -> ProjectStatus?): ProjectStatus? =
        chats.filter { it.isLive }.map { it.chat.signal }.let { if (it.isEmpty()) null else project(it) }

    /** Every chat with its subchats below it. */
    val all: List<ChatNode> get() = ChatNode.tree(chats)

    /** The five most recent, plus every one that runs or waits, or whose subchats do, in the list's order. Subchats don't count. */
    val recent: List<ChatNode> get() = all.filterIndexed { index, node -> index < RECENT || node.row.busy || node.runs }

    private companion object {
        const val RECENT = 5
    }
}

/**
 * One row per chat, newest first: an online device's row wins; else the copy
 * kept on this phone, also over an offline device's last known row.
 */
fun mergedChats(devices: List<DeviceChats>, copies: List<MirroredChat>): List<ChatOnDevice> {
    val live = devices.flatMap { device -> device.chats.map { ChatOnDevice(device.id, device.name, it, online = device.online, notAllowed = device.reach == Reach.NOT_ALLOWED, away = device.away) } }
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

/** The row [held] as it is now, or as it was when it's gone. */
fun List<ChatOnDevice>.now(held: ChatOnDevice): ChatOnDevice = firstOrNull { it.device == held.device && it.chat.id == held.chat.id } ?: held

/** The project's icon; a folder from a device that knows no icons yet. */
val ProjectRow.icon: AitvarasGlyph get() = AitvarasGlyph.entries.firstOrNull { it.id == glyph } ?: AitvarasGlyph.Folder

/** Every chat in its project, the archived ones apart. One whose project isn't known here is still shown, under no project. */
fun chatFolders(projects: List<ProjectRow>, chats: List<ChatOnDevice>): List<ChatFolder> {
    val inProject = chats.groupBy { it.chat.projectId }
    val known = projects.map { it.id }.toSet()
    val unfiled = chats.filter { it.chat.projectId !in known }
    fun folder(id: String, name: String, chats: List<ChatOnDevice>, glyph: AitvarasGlyph = AitvarasGlyph.Folder): ChatFolder {
        val (archived, active) = chats.partition { it.chat.archived }
        return ChatFolder(id, name, active, glyph, archived)
    }
    return projects.map { folder(it.id, it.name, inProject[it.id].orEmpty(), it.icon) } +
        if (unfiled.isEmpty()) emptyList() else listOf(folder("", "Chats without a project", unfiled))
}
