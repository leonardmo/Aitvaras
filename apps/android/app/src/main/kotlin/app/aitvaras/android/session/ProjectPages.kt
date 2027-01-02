package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.ProjectMirrors
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingsListener
import uniffi.aitvaras_viewmodels.SettingsPatch

/** An agent with its model; empty model and effort leave them to the agent. */
data class AgentChoice(val agent: ChatAgent, val model: String = "", val effort: String = "")

/** A project that isn't created yet: a name, and a folder on at least one device. */
class ProjectDraft(device: String?) {
    var name by mutableStateOf("")

    /** By device; null is the default folder there. */
    var folders by mutableStateOf(device?.let { mapOf<String, String?>(it to null) }.orEmpty())
        private set

    /** Devices whose chosen folder is a repository. */
    private var repositories by mutableStateOf(emptySet<String>())

    /** How the files reach other devices, once the user picked it. */
    var storage by mutableStateOf<ProjectStorage?>(null)
    var runsOn by mutableStateOf<NewChatsRunOn>(NewChatsRunOn.ThisDevice)
    var mirrors by mutableStateOf<ProjectMirrors>(ProjectMirrors.AllDevices)
    var creating by mutableStateOf(false)

    /** MCP servers the user switched here; the others follow their own "All projects". */
    var servers by mutableStateOf<Map<String, Boolean>>(emptyMap())

    /** Git for a folder that is a repository, until the user picks. */
    val files get() = storage ?: if (repositories.isEmpty()) ProjectStorage.LinkedFolder else ProjectStorage.Git

    fun setFolder(device: String, path: String?, isGit: Boolean) {
        folders = folders + (device to path)
        repositories = if (path != null && isGit) repositories + device else repositories - device
    }

    /** The device the project is created on: of those with a folder, one that can be reached now, else the one listed first. */
    fun first(all: List<String>, reachable: List<String>) = reachable.firstOrNull { it in folders } ?: all.firstOrNull { it in folders }

    /** One that is no longer paired gets no folder and no copies. */
    fun keepOnly(paired: Set<String>, thisPhone: String?) {
        for (gone in folders.keys - paired) leaveOut(gone)
        (mirrors as? ProjectMirrors.Selected)?.let { chosen ->
            val left = chosen.devices.filter { it in paired || it == thisPhone }
            // Not on all devices: the user chose fewer.
            if (left != chosen.devices) mirrors = if (left.isEmpty()) ProjectMirrors.Off else ProjectMirrors.Selected(left)
        }
    }

    /** The device gets no folder, so nothing can be only there. */
    fun leaveOut(device: String) {
        folders = folders - device
        repositories = repositories - device
        if (storage == ProjectStorage.OneDevice(device)) storage = null
        if (runsOn == NewChatsRunOn.Device(device)) runsOn = NewChatsRunOn.ThisDevice
    }
}

/** "New chats start with": the four settings behind it, by id. */
object ProjectStart {
    const val AGENT = "project.chats.agent"
    const val MODEL = "project.chats.model"
    const val EFFORT = "project.chats.effort"
    const val MODE = "project.chats.mode"

    /** The command that sets up each new worktree. */
    const val SETUP = "project.setup.command"

    /** Who reviews the project's changes (chat.md, "Review with fresh eyes"). */
    private const val REVIEW_AGENT = "project.review.agent"
    private const val REVIEW_MODEL = "project.review.model"
    private const val REVIEW_EFFORT = "project.review.effort"
    const val REVIEW_ALWAYS = "project.review.always"

    fun agent(choice: AgentChoice?) = settings(choice, AGENT, MODEL, EFFORT)
    fun reviewer(choice: AgentChoice?) = settings(choice, REVIEW_AGENT, REVIEW_MODEL, REVIEW_EFFORT)

    private fun settings(choice: AgentChoice?, agent: String, model: String, effort: String): List<Pair<String, String?>> = listOf(
        agent to choice?.let { SettingValues.quoted(it.agent.id) },
        model to choice?.let { SettingValues.quoted(it.model) },
        effort to choice?.let { SettingValues.quoted(it.effort) },
    )

    /** Full access is never a default (D14), so it isn't kept. */
    fun mode(mode: ChatMode?): Pair<String, String?>? = when (mode) {
        ChatMode.FULL_ACCESS -> null
        null -> MODE to null
        else -> MODE to SettingValues.quoted(if (mode == ChatMode.ASK) "ask" else "auto")
    }

    fun agent(rows: List<SettingRow>) = choice(rows, AGENT, MODEL, EFFORT)

    /** Null is the chat's own model. */
    fun reviewer(rows: List<SettingRow>) = choice(rows, REVIEW_AGENT, REVIEW_MODEL, REVIEW_EFFORT)

    private fun choice(rows: List<SettingRow>, agent: String, model: String, effort: String): AgentChoice? =
        own(rows, agent)?.let { AgentChoice(chatAgent(it), own(rows, model).orEmpty(), own(rows, effort).orEmpty()) }

    fun mode(rows: List<SettingRow>): ChatMode? = own(rows, MODE)?.let { if (it == "ask") ChatMode.ASK else ChatMode.AUTO }

    fun setup(rows: List<SettingRow>): String = own(rows, SETUP).orEmpty()

    private fun own(rows: List<SettingRow>, id: String) = rows.firstOrNull { it.id == id && !it.isDefault }?.let { SettingValues.string(it.valueJson) }
}

/** One project's own settings, while its page is open. */
class ProjectSettings(core: AitvarasCore, project: String, private val main: CoroutineScope) {
    private val rows = KeyedList<SettingRow>()
    val agent get() = ProjectStart.agent(rows.rows)
    val mode get() = ProjectStart.mode(rows.rows)
    val reviewer get() = ProjectStart.reviewer(rows.rows)

    /** "Always review changes", with the core's words. */
    val reviewsAlways get() = rows.rows.firstOrNull { it.id == ProjectStart.REVIEW_ALWAYS }
    val setup get() = ProjectStart.setup(rows.rows)

    private val subscription = core.subscribeSettings(project, object : SettingsListener {
        override fun onPatches(patches: List<SettingsPatch>) {
            main.launch { rows.apply(patches.map { it.edit() }) }
        }
    })

    fun close() {
        main.launch { subscription.end() }
    }
}
