package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.NewChatDefaultsView
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.ProjectRow

/** A chat that isn't started yet: its first message and where and how it runs. */
class NewChat(private val session: Session, project: ProjectRow) {
    var project by mutableStateOf(project)
        private set
    var device by mutableStateOf<PairedDevice?>(null)

    /** The session keeps it, also when the user looks at something else first. */
    var draft by session::newDraft
    var agent by mutableStateOf(ChatAgent.CLAUDE_CODE)
        private set

    /** Empty: the agent's default. */
    var model by mutableStateOf("")
        private set
    var effort by mutableStateOf("")
    var mode by mutableStateOf(ChatMode.ASK)
    val starting get() = session.startingChat
    private var account: String? = null

    init {
        choose(project)
    }

    /** Another project brings its own defaults (settings-and-empty-states.md, "New chats"). */
    fun choose(project: ProjectRow) {
        this.project = project
        device = preferred(session.devices.sortedByDescending { hasFolder(it) }, project.runsOn, PairedDevice::id, PairedDevice::takesChats)
        session.act {
            val defaults = session.core.newChatDefaults(project.id)
            if (this.project.id == project.id) use(defaults)
        }
    }

    /** General has its own folder everywhere. */
    fun hasFolder(device: PairedDevice) = project.isGeneral || device.project(project.id)?.folder != null

    private fun use(defaults: NewChatDefaultsView) {
        agent = if (defaults.agent == "codex") ChatAgent.CODEX else ChatAgent.CLAUDE_CODE
        account = defaults.account
        model = defaults.model
        effort = defaults.effort
        mode = defaults.mode
    }

    fun choose(agent: ChatAgent) {
        if (agent == this.agent) return
        this.agent = agent
        // Models, efforts and accounts belong to one agent.
        account = null
        model = ""
        effort = ""
    }

    fun choose(model: ChatModel) {
        this.model = model.id
        if (effort !in model.efforts) effort = ""
    }

    fun start() {
        val text = draft.trim()
        val target = device ?: return
        // As it was at Start: the user may choose other things while it starts.
        val chosen = Chosen(project.id, agent, model, effort, mode)
        val account = account
        if (text.isEmpty() || starting) return
        session.startingChat = true
        session.act {
            try {
                val id = target.core.startChatWith(chosen.project, chosen.agent, text, chosen.mode, chosen.model.ifEmpty { null }, chosen.effort.ifEmpty { null }, account)
                if (draft.trim() == text) draft = ""
                // Not over what the user went to meanwhile.
                if (session.newChat === this@NewChat) {
                    session.leaveNewChat()
                    session.open(target, id)
                }
                session.remember(chosen.project, chosen.agent, chosen.model, chosen.effort, chosen.mode)
            } finally {
                session.startingChat = false
            }
        }
    }

    private class Chosen(val project: String, val agent: ChatAgent, val model: String, val effort: String, val mode: ChatMode)

    companion object {
        /**
         * The device a project's new chats run on; else one that can be
         * reached now. "This device" is a device with agents, never the phone.
         */
        fun <D> preferred(devices: List<D>, runsOn: NewChatsRunOn?, id: (D) -> String, takesChats: (D) -> Boolean): D? =
            (runsOn as? NewChatsRunOn.Device)?.let { chosen -> devices.firstOrNull { id(it) == chosen.device } }
                ?: devices.firstOrNull(takesChats) ?: devices.firstOrNull()
    }
}
