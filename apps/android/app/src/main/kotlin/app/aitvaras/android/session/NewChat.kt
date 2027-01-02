package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.LocalModelState
import uniffi.aitvaras_viewmodels.NewChatDefaultsView
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStorage

/** A chat that isn't started yet: its first message and where and how it runs. */
class NewChat(
    private val session: Session, project: ProjectRow,
    /** Set for a new subchat (chat.md, "Subchats"): it runs where its parent does, and in its project. */
    val parent: Parent? = null,
) {
    class Parent(val device: PairedDevice, chat: ChatSummary) {
        private val first = chat

        /** As it is now: its mode may change while the user writes. */
        val chat get() = device.chat(first.id) ?: first
        val place get() = DraftPlace.NewSubchat(first.id)
    }

    /** The parent that was open, which Back leads to. */
    var backTo: String? = null
    var project by mutableStateOf(project)
        private set
    private var chosenDevice by mutableStateOf<PairedDevice?>(null)
    var device
        get() = chosenDevice
        set(to) {
            val same = to?.id == chosenDevice?.id
            chosenDevice = to
            own = (if (same) own else own.elsewhere(agent)).on(agent)
            holdLocal()
        }

    /** The project's draft. The session keeps it, also when the user looks at something else first. */
    internal var written by mutableStateOf(session.drafts[parent?.place ?: project.newChatPlace])
        private set
    var draft
        get() = written.text
        set(text) {
            written.text = text
        }
    private var chosenAgent by mutableStateOf(ChatAgent.CLAUDE_CODE)

    /** The device a local model was picked on; a default has none. */
    private var localOn by mutableStateOf<String?>(null)

    /** The device whose local models the text was written for, as the default: should it lose them, the text doesn't go to a cloud agent instead. */
    private var heldOn by mutableStateOf<String?>(null)

    /** The choice, as the device can run it: never on an agent nobody set up there, nor on local models it doesn't have. */
    val agent
        get() = when {
            LocalModels.runs(chosenAgent, chosenModel, device?.id.let { it != null && (it == localOn || it == heldOn) }, device?.details) -> ChatAgent.PI
            chosenAgent != ChatAgent.PI && (instead == null || accounts.any { it.agent == chosenAgent }) -> chosenAgent
            else -> instead?.agent ?: ChatAgent.CLAUDE_CODE
        }

    /** The device's own agent, where the chosen one can't run. */
    private val instead get() = accounts.firstOrNull()

    /** Empty also while the device hasn't said. */
    private val accounts get() = device?.details?.accounts.orEmpty()

    /** Empty: the agent's default. */
    val model get() = if (agent == chosenAgent) chosenModel else ""
    private var chosenModel by mutableStateOf("")

    /** Empty: the model's default. A level belongs to one agent; choosing one keeps what it was chosen for. */
    var effort: String
        get() = if (agent == chosenAgent) chosenEffort else ""
        set(level) {
            touched = true
            adopt()
            chosenEffort = level
        }
    private var chosenEffort by mutableStateOf("")
    val mode: ChatMode
        get() {
            val mode = own.mode(agent) ?: usualMode
            return if (modeLimit?.allows(mode) != false) mode else modeLimit?.most ?: mode
        }

    /** A subchat never may more than its parent. */
    val modeLimit get() = parent?.let { ModeLimit.forNew(it.chat) }

    /** What the user chose here; it stays when the agent changes. */
    private var own by mutableStateOf(OwnMode())
    private var defaultMode by mutableStateOf(ChatMode.ASK)

    /** No reviewer reads along on a local model, so its chats have a mode of their own to start in, that of the device. */
    private val usualMode get() = if (parent != null) {
        // The parent's. No reviewer reads along on a local model, so none starts in Auto by itself because its parent has Full access.
        parent.chat.mode.takeIf { it != ChatMode.FULL_ACCESS } ?: if (agent == ChatAgent.PI) ChatMode.ASK else ChatMode.AUTO
    } else if (agent == ChatAgent.PI) device?.project(project.id)?.localMode ?: ChatMode.ASK else defaultMode

    /** Full access until the user turns it off, instead of for its usual time. */
    val fullAccessOpen get() = own.open(agent)
    val starting get() = session.startingChat

    /** What is left of the limits on the device it would run on. */
    val usage get() = Usage.of(device, agent, account, shownModel)

    /** The files of its first message, kept like its text. */
    val attachments get() = written.attachments

    /** A git project's chat can work in a folder and on a branch of its own. */
    val offersWorktree get() = project.storage is ProjectStorage.Git

    /** On as soon as another chat of the project already works in its folder there, until the user says otherwise. */
    var worktree: Boolean
        get() = offersWorktree && (ownWorktree ?: (device?.chats?.rows.orEmpty().any { it.worksInFolder(project.id) }))
        set(on) {
            ownWorktree = on
        }
    private var ownWorktree by mutableStateOf<Boolean?>(null)
    private var chosenAccount by mutableStateOf<String?>(null)

    /** The chosen one, else another of the same agent there. */
    val account: String?
        get() {
            val own = accounts.filter { it.agent == agent }
            val there = own.firstOrNull { agent == chosenAgent && it.id == (chosenAccount ?: agent.id) } ?: own.firstOrNull()
            return if (there == null) chosenAccount.takeIf { agent == chosenAgent } else there.id.takeIf { it != agent.id }
        }

    /** The user chose an agent or model for this project: its defaults come too late then. */
    private var touched by mutableStateOf(false)

    /** The defaults are read. Until then nothing starts on them: they may name a local model. */
    private var known by mutableStateOf(false)

    init {
        if (parent == null) choose(project) else asParent(parent)
    }

    /** A new subchat starts with what its parent runs on, or with what was picked for the text it has already. */
    private fun asParent(parent: Parent) {
        val pick = if (written.waits) written.pick else null
        written.chat = this
        device = parent.device
        val chat = parent.chat
        chosenAgent = chat.agent ?: ChatAgent.CLAUDE_CODE
        chosenAccount = chat.account
        chosenModel = chat.model
        chosenEffort = chat.effort
        localOn = parent.device.id.takeIf { chosenAgent == ChatAgent.PI }
        known = true
        pick?.let(::restore)
    }

    /**
     * Another project brings its own defaults (settings-and-empty-states.md, "New chats"), or what was picked for the draft
     * it has already. What is written goes along, except a message that is on its way.
     */
    fun choose(project: ProjectRow) {
        val before = written
        // As it is now, should its text stay there.
        val left = before.pick
        written = session.drafts[project.newChatPlace]
        val pick = if (written.waits) written.pick else null
        if (before.chat === this) {
            before.pick = left
            before.chat = null
        }
        if (!before.starting && !written.starting) session.drafts.move(before, written)
        written.pick = pick
        written.chat = this
        session.newPlace = project.newChatPlace
        this.project = project
        touched = false
        known = false
        heldOn = null
        ownWorktree = null
        own = OwnMode()
        // Not that of the project before, should this one's not be readable.
        defaultMode = ChatMode.ASK
        device = usualDevice()
        readDefaults()
        pick?.let(::restore)
    }

    private fun usualDevice(): PairedDevice? {
        // Files that stay on one device run nowhere else.
        val runsOn = (project.storage as? ProjectStorage.OneDevice)?.let { NewChatsRunOn.Device(it.device) } ?: project.runsOn
        return preferred(session.devices, runsOn, PairedDevice::id, PairedDevice::takesChats, project.createdOn, ::hasFolder, ::lacksFolder)
    }

    /** The devices changed: one that had none yet takes its own. What is written for a device that is gone waits for the user's choice. */
    internal fun findDevice() {
        if (parent != null || device != null) return
        val meant = written.pick?.device?.takeIf { written.waits }
        device = if (meant == null) usualDevice() else session.devices.firstOrNull { it.id == meant }
        if (meant != null) holdRestored()
    }

    /** What is written while it runs on a local model belongs to it, until nothing waits any more or the user chooses another agent or device. */
    internal fun holdLocal() {
        val here = device?.id
        val held = written.waits && chosenAgent == ChatAgent.PI && (heldOn == here || known && agent == ChatAgent.PI)
        heldOn = here.takeIf { held }
    }

    /** One that came back was local when it was saved, also where its server is gone now. */
    private fun holdRestored() {
        if (touched && written.waits && chosenAgent == ChatAgent.PI && localOn == null) heldOn = device?.id
    }

    /** Also when the user comes back to it: what they didn't choose follows the defaults, which may have changed since. */
    fun readDefaults() {
        if (parent != null) return
        val project = project
        session.act {
            val defaults = session.core.newChatDefaults(project.id)
            if (this.project.id == project.id) use(defaults)
        }
    }

    /** Why it can't start now. */
    val problem: String?
        get() {
            val device = device
            return when {
                device == null -> "Pair a Mac or a server first. Agents don't run on the phone yet."
                !device.isOnline -> "${device.row.name} can't be reached now."
                device.isBlocked -> "${device.row.name} doesn't let this phone run chats yet."
                needsAgent -> "Add an agent to start chatting."
                !hasFolder(device) -> "${device.row.name} has no folder for ${project.name} yet."
                else -> null
            }
        }

    /** A local model picked before waits for its server instead, which the chip says. */
    val needsAgent get() = localOn == null && device?.needsAgent == true

    /** Files that are still being added go along, so it waits for them. */
    val canStart get() = written.waits && canStartOnceWritten

    /** Everything but the message itself is there. */
    val canStartOnceWritten get() = !attachments.adding && !starting && (known || touched) && problem == null

    /** It says that it has none. One that is away or doesn't let this phone in says nothing. */
    private fun lacksFolder(device: PairedDevice) = !hasFolder(device) && device.project(project.id) != null

    /** General has its own folder everywhere. */
    fun hasFolder(device: PairedDevice) = project.isGeneral || device.project(project.id)?.folder != null

    /** Written for a local model as the default: it stays with it, so no cloud agent gets the text because the default changed. */
    private val onLocalDefault get() = known && !touched && written.waits && chosenAgent == ChatAgent.PI && agent == ChatAgent.PI

    /** The device, if the default's model is on one of its servers. Else its own choice runs. */
    private val modelHome get() = device?.takeIf { on -> on.details?.modelServers.orEmpty().any { chosenModel.startsWith("${it.id}/") } }?.id

    private fun use(defaults: NewChatDefaultsView) {
        val changed = chosenAgent != chatAgent(defaults.agent) || chosenModel != defaults.model
        if (onLocalDefault && changed) {
            localOn = modelHome
            if (localOn == null) chosenModel = ""
            touched = true
        }
        // For a local model the mode is its own; the others' is in the project.
        defaultMode = if (chatAgent(defaults.agent) == ChatAgent.PI) session.projects.rows.firstOrNull { it.id == project.id }?.mode ?: ChatMode.ASK else defaults.mode
        known = true
        if (touched) return
        chosenAgent = chatAgent(defaults.agent)
        chosenAccount = defaults.account
        localOn = null
        chosenModel = defaults.model
        chosenEffort = defaults.effort
        own = own.on(agent)
        holdLocal()
    }

    fun endFullAccess() {
        // Where Full access is the usual one, ending it still ends it.
        val before = own.before ?: if (usualMode != ChatMode.FULL_ACCESS) null else if (agent == ChatAgent.PI) ChatMode.ASK else ChatMode.AUTO
        own = OwnMode(before)
    }

    fun choose(mode: ChatMode, open: Boolean = false) {
        own = own.choose(mode, open, agent, this.mode == ChatMode.FULL_ACCESS)
    }

    /** One account of an agent; null is its first one. */
    fun choose(agent: ChatAgent, account: String?) {
        if (agent == this.agent && account == this.account) return choose(agent)
        touched = true
        chosenAgent = agent
        chosenAccount = account
        localOn = null
        own = own.on(this.agent)
        // Accounts may offer other models.
        chosenModel = ""
        chosenEffort = ""
    }

    fun choose(agent: ChatAgent) {
        touched = true
        if (agent == this.agent) return adopt()
        chosenAgent = agent
        localOn = null
        own = own.on(this.agent)
        // Models, efforts and accounts belong to one agent.
        chosenAccount = null
        chosenModel = ""
        chosenEffort = ""
    }

    /** What the device made of the choice is the user's own now. */
    private fun adopt() {
        val (agent, account) = agent to account
        if (agent == chosenAgent) return
        chosenAgent = agent
        chosenAccount = account
        chosenModel = ""
        chosenEffort = ""
    }

    fun choose(model: ChatModel) {
        touched = true
        adopt()
        chosenModel = model.id
        if (chosenEffort !in model.efforts) chosenEffort = ""
    }

    /** A model of one of the device's model servers. */
    fun chooseLocal(choice: String) {
        choose(ChatAgent.PI)
        chosenAgent = ChatAgent.PI
        localOn = device?.id
        own = own.on(agent)
        chosenModel = choice
    }

    /** A local model belongs to one device: on another one it's that device's own choice. One picked there stays, and says that it is gone. */
    val shownModel get() = if (localOn != device?.id && LocalModels.of(device, agent, model)?.state == LocalModelState.GONE) "" else model

    /** Its choices, for after Android ended the app. */
    val saved: SavedPick
        get() {
            // Picked on one device and written for another: the model belongs to the first, the text to the second.
            val moved = localOn != null && localOn != device?.id && heldOn != null && heldOn == device?.id
            val home = if (moved) heldOn else if (onLocalDefault && parent == null) modelHome else localOn
            val there = device?.details?.modelServers.orEmpty().any { server -> server.models.any { it.choice == chosenModel } }
            val model = if (moved && !there) "" else if (onLocalDefault && home == null) "" else chosenModel
            return SavedPick(project.newChatPlace.project, device?.id, touched || onLocalDefault, chosenAgent.name, chosenAccount, model, chosenEffort, home, own.mode(agent)?.takeIf { it != ChatMode.FULL_ACCESS }?.name)
        }

    /** As it was when Android ended the app. Without its device, the user has to choose one. */
    private fun restore(saved: SavedPick) {
        // A subchat runs where its parent does.
        if (saved.device != null && parent == null) device = session.devices.firstOrNull { it.id == saved.device }
        own = OwnMode(ChatMode.entries.firstOrNull { it.name == saved.mode })
        if (!saved.touched) return
        touched = true
        chosenAgent = ChatAgent.entries.firstOrNull { it.name == saved.agent } ?: return
        chosenAccount = saved.account
        chosenModel = saved.model
        chosenEffort = saved.effort
        // A local model never becomes a cloud agent because the parent moved.
        localOn = if (parent == null) saved.localOn else parent.device.id.takeIf { chosenAgent == ChatAgent.PI }
        holdRestored()
    }

    /** What is written for it goes on with everything chosen here, unless its device is gone. */
    val goesOn get() = written.waits && session.devices.any { it === device }

    fun start() {
        if (canStart) starter()?.invoke(written)
    }

    /** Starts it with everything chosen now, once its message is complete. */
    internal fun starter(): SendMessage? {
        val target = device ?: return null
        // As it was at Start: the user may choose other things while it starts.
        val chosen = Chosen(project.id, agent, shownModel, effort, mode)
        val account = account
        // What only this device made of it is no choice for the next chat.
        val asChosen = agent == chosenAgent && shownModel == model
        val ownFolder = worktree
        val open = fullAccessOpen
        return { sent -> if (sent.waits && !sent.attachments.adding && !starting) start(sent, target, chosen, account, asChosen, ownFolder, open) }
    }

    private fun start(sent: Draft, target: PairedDevice, chosen: Chosen, account: String?, asChosen: Boolean, ownFolder: Boolean, open: Boolean) {
        val text = sent.text.trim()
        val files = sent.attachments.ready.map { it.id }
        sent.starting = true
        session.startingChat = true
        session.act {
            try {
                val id = if (parent != null) target.core.startSubchat(
                    parent.chat.id, chosen.project, chosen.agent, text, chosen.mode, ownFolder, files, chosen.model.ifEmpty { null }, chosen.effort.ifEmpty { null }, account,
                ) else target.core.startChatWith(chosen.project, chosen.agent, text, chosen.mode, chosen.model.ifEmpty { null }, chosen.effort.ifEmpty { null }, account, ownFolder, files)
                // It started with the usual limit, which stays if this fails.
                if (open) session.act { target.core.setFullAccess(id, true) }
                sent.attachments.sent(files.toSet())
                if (sent.text.trim() == text) sent.text = ""
                // Not over what the user went to meanwhile.
                if (session.newChat === this@NewChat && written === sent) {
                    // What was added meanwhile goes along into its field.
                    session.drafts.move(sent, session.drafts[DraftPlace.Chat(id)])
                    session.leaveNewChat()
                    session.open(target, id)
                }
                // What a subchat runs on is for its own task.
                if (parent != null) return@act
                // No time limit is for this chat alone.
                if (asChosen) session.remember(chosen.project, chosen.agent, chosen.model, chosen.effort, chosen.mode.takeIf { !open }, account)
                if (open && chosen.agent != ChatAgent.PI) session.forgetFullAccess(chosen.project)
            } finally {
                sent.starting = false
                session.startingChat = false
            }
        }
    }

    private class Chosen(val project: String, val agent: ChatAgent, val model: String, val effort: String, val mode: ChatMode)

    /**
     * The mode the user chose for the new chat. Full access on Pi keeps the
     * sandbox and elsewhere it doesn't, so it goes when the agent changes
     * between them: nobody leaves the sandbox by picking a model.
     */
    data class OwnMode(private val chosen: ChatMode? = null, private val open: Boolean = false, private val onPi: Boolean = false, val before: ChatMode? = null) {
        fun mode(agent: ChatAgent) = if (stays(agent)) chosen else before

        fun open(agent: ChatAgent) = open && stays(agent)

        /** For good: going back to the first agent doesn't bring Full access back. */
        fun on(agent: ChatAgent) = if (stays(agent)) this else OwnMode(before)

        /** On another device: Full access was for the first one, a stricter mode stays. */
        fun elsewhere(agent: ChatAgent) = if (mode(agent) == ChatMode.FULL_ACCESS) OwnMode(before) else this

        private fun stays(agent: ChatAgent) = chosen != ChatMode.FULL_ACCESS || onPi == (agent == ChatAgent.PI)

        /** From Full access to Full access, as with another length, keeps what was before. */
        fun choose(mode: ChatMode, open: Boolean, agent: ChatAgent, fromFullAccess: Boolean) =
            OwnMode(mode, open, agent == ChatAgent.PI, if (fromFullAccess) before else mode(agent))
    }

    companion object {
        /**
         * The device a project's new chats run on; else the one it was
         * created on ([createdOn]); else one with its folder, first one that
         * can be reached now (projects.md, "New chats run on"). "This device"
         * is a device with agents, never the phone.
         */
        fun <D> preferred(
            devices: List<D>, runsOn: NewChatsRunOn?, id: (D) -> String, takesChats: (D) -> Boolean, createdOn: String? = null, hasFolder: (D) -> Boolean = { true },
            lacksFolder: (D) -> Boolean = { !hasFolder(it) },
        ): D? {
            fun named(device: String?) = devices.firstOrNull { id(it) == device }
            val ready = devices.filter(hasFolder)
            // In a new project the first folder is still on its way.
            return named((runsOn as? NewChatsRunOn.Device)?.device) ?: named(createdOn)?.takeIf { ready.isEmpty() || !lacksFolder(it) }
                ?: ready.firstOrNull(takesChats) ?: ready.firstOrNull() ?: devices.firstOrNull(takesChats) ?: devices.firstOrNull()
        }
    }
}

/** Whether it works in the project's own folder, also while it waits for the user. */
internal fun ChatSummary.worksInFolder(project: String) =
    projectId == project && worktree == null && !archived && (state == ChatState.RUNNING || state == ChatState.NEEDS_YOU)
