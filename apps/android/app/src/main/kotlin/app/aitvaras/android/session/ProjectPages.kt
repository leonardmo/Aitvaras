package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingsListener
import uniffi.aitvaras_viewmodels.SettingsPatch

/** An agent with its model; empty model and effort leave them to the agent. */
data class AgentChoice(val agent: ChatAgent, val model: String = "", val effort: String = "")

/** The page of Chats that is open over the list (projects.md, "One home for project settings"). */
sealed interface ProjectPage {
    class New(val draft: ProjectDraft) : ProjectPage
    data class Existing(val id: String) : ProjectPage
}

/** A project that isn't created yet. */
class ProjectDraft {
    var name by mutableStateOf("")
    var instructions by mutableStateOf("")

    /** A folder per device that gets one; null is the default one there. */
    val folders = mutableStateMapOf<String, String?>()

    /** MCP servers switched here; the others stay as they are for a new project. */
    val servers = mutableStateMapOf<String, Boolean>()

    /** Null: what was used last. */
    var agent by mutableStateOf<AgentChoice?>(null)
    var mode by mutableStateOf<ChatMode?>(null)
    var creating by mutableStateOf(false)

    /** What is still missing, or null when it can be created. */
    val missing: String?
        get() = when {
            name.isBlank() -> "Give it a name first."
            folders.isEmpty() -> "It needs a folder on at least one device."
            else -> null
        }
}

/** "New chats start with": the four settings behind it, by id. */
object ProjectStart {
    const val AGENT = "project.chats.agent"
    const val MODEL = "project.chats.model"
    const val EFFORT = "project.chats.effort"
    const val MODE = "project.chats.mode"

    fun agent(choice: AgentChoice?): List<Pair<String, String?>> = listOf(
        AGENT to choice?.let { SettingValues.quoted(if (it.agent == ChatAgent.CODEX) "codex" else "claude") },
        MODEL to choice?.let { SettingValues.quoted(it.model) },
        EFFORT to choice?.let { SettingValues.quoted(it.effort) },
    )

    /** Full access is never a default (D14), so it isn't kept. */
    fun mode(mode: ChatMode?): Pair<String, String?>? = when (mode) {
        ChatMode.FULL_ACCESS -> null
        null -> MODE to null
        else -> MODE to SettingValues.quoted(if (mode == ChatMode.ASK) "ask" else "auto")
    }

    fun agent(rows: List<SettingRow>): AgentChoice? {
        val agent = own(rows, AGENT) ?: return null
        return AgentChoice(if (agent == "codex") ChatAgent.CODEX else ChatAgent.CLAUDE_CODE, own(rows, MODEL).orEmpty(), own(rows, EFFORT).orEmpty())
    }

    fun mode(rows: List<SettingRow>): ChatMode? = own(rows, MODE)?.let { if (it == "ask") ChatMode.ASK else ChatMode.AUTO }

    private fun own(rows: List<SettingRow>, id: String) = rows.firstOrNull { it.id == id && !it.isDefault }?.let { SettingValues.string(it.valueJson) }
}

/** One project's own settings, while its page is open. */
class ProjectSettings(core: AitvarasCore, project: String, private val main: CoroutineScope) {
    private val rows = KeyedList<SettingRow>()
    val agent get() = ProjectStart.agent(rows.rows)
    val mode get() = ProjectStart.mode(rows.rows)

    private val subscription = core.subscribeSettings(project, object : SettingsListener {
        override fun onPatches(patches: List<SettingsPatch>) {
            main.launch { rows.apply(patches.map { it.edit() }) }
        }
    })

    fun close() {
        main.launch { subscription.end() }
    }
}
