package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.ProjectDeletionListener
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.NewProject
import uniffi.aitvaras_viewmodels.NewProjectFolder
import uniffi.aitvaras_viewmodels.ProjectMirrors
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStorage

/** The core's question before a project is deleted. */
class ProjectDeletion(val card: String, val name: String, val memories: UInt) {
    var answered by mutableStateOf(false)

    val memoryMessage
        get() = when (memories) {
            0u -> "No memories will move to Trash."
            1u -> "1 memory will move to Trash."
            else -> "%,d memories will move to Trash.".format(memories.toLong())
        }
}

/** Projects, their page and their folders on the devices (projects.md). */
class ProjectActions(private val session: Session, private val main: CoroutineScope) {
    /** The project whose page is open over the list (projects.md, "One home for project settings"). */
    var page by mutableStateOf<String?>(null)
        private set

    /** The project being created, while its sheet is open. */
    var draft by mutableStateOf<ProjectDraft?>(null)
        private set

    /** What was typed stays when the sheet closes, until the project is created. */
    private var kept: ProjectDraft? = null
    var deletion by mutableStateOf<ProjectDeletion?>(null)
        private set
    private var deleting = false

    /** The chat its page was opened from, which Back leads to. */
    private var backTo: Pair<PairedDevice?, String>? = null

    /** [from] is the open chat, which would cover the page. */
    fun open(id: String, from: OpenChat? = null) {
        backTo = from?.let { it.device to it.id }
        if (from != null) session.closeChat()
        page = id
    }

    /** The user goes back from a project's page: to the chat, if it is still there. */
    fun back() {
        val (device, chat) = backTo.also { close() } ?: return
        if (if (device == null) session.copy(chat) != null else device in session.devices && device.chat(chat) != null) session.open(device, chat)
    }

    fun startNew() {
        val first = session.devices.firstOrNull { it.takesChats }?.id
        val new = kept ?: ProjectDraft(first).also { kept = it }
        // Unpaired since, or paired only now.
        new.keepOnly(session.devices.map { it.id }.toSet(), session.core.deviceId())
        if (new.folders.isEmpty() && first != null) new.setFolder(first, null, false)
        draft = new
    }

    fun closeNew() {
        draft = null
    }

    fun close() {
        backTo = null
        page = null
    }

    /** Creates it and opens a new chat in it. Its folders follow once the project has synced to their devices. */
    fun create(new: ProjectDraft) {
        val first = new.first(session.devices.map { it.id }, session.devices.filter { it.takesChats }.map { it.id })
        if (new.name.isBlank() || first == null || new.creating) return
        new.creating = true
        session.act {
            val core = session.core
            val id = try {
                core.createProjectWith(NewProject(new.name.trim(), "", NewProjectFolder.Elsewhere, first)).id
            } catch (error: Throwable) {
                new.creating = false
                throw error
            }
            // The project is there from here on, and Create stays off, so that there is only one: what fails now can be set again on its page.
            val files = new.files
            var filesSet = false
            try {
                // Before the folders, which are set up by it.
                if (files != ProjectStorage.LinkedFolder) core.setProjectStorage(id, files)
                filesSet = true
                if (new.runsOn != NewChatsRunOn.ThisDevice) core.setProjectRunsOn(id, new.runsOn)
                if (new.mirrors != ProjectMirrors.AllDevices) core.setProjectMirrors(id, new.mirrors)
                for (server in session.servers.rows) new.servers[server.id]?.takeIf { it != server.allProjects }?.let { core.setMcpServerOn(server.id, id, it) }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                session.lastError = error.words()
            }
            for ((device, path) in new.folders) folderOnceSynced(id, device, path, files.takeIf { filesSet })
            repeat(50) { if (session.projects.rows.none { it.id == id }) delay(20) }
            if (kept === new) kept = null
            // Closed meanwhile, it leaves the user where they are.
            if (draft !== new) return@act
            draft = null
            session.startNewChat(id)
        }
    }

    /** [files] has to be there as well: the folder is set up by it. */
    private fun folderOnceSynced(project: String, device: String, path: String?, files: ProjectStorage?) = main.launch {
        repeat(150) {
            val there = session.devices.firstOrNull { it.id == device } ?: return@launch
            val row = there.project(project)
            if (row != null && (files == null || row.storage == files)) {
                setFolder(there, project, path)
                return@launch
            }
            delay(200)
        }
        val name = session.devices.firstOrNull { it.id == device }?.row?.name ?: "The device"
        session.lastError = "$name hasn't got the project yet. Choose its folder there on the project's page."
    }

    /** Gets the project's code into its folder there, or looks again. */
    fun setUp(device: PairedDevice, project: String) = session.act { device.core.setUpProject(project) }

    /** Null is the default folder there, created if missing. */
    fun setFolder(device: PairedDevice, project: String, path: String?) = session.act {
        if (path == null) device.core.createProjectFolder(project) else device.core.setProjectFolder(project, path)
    }

    fun removeFolder(device: PairedDevice, project: String) = session.act { device.core.setProjectFolder(project, null) }

    /** Asks through the core's own card; it deletes only after [answer]. */
    fun delete(project: ProjectRow) {
        if (deleting) return
        if (session.allChats.any { it.chat.projectId == project.id }) {
            session.lastError = "This project still has chats."
            return
        }
        deleting = true
        session.act {
            try {
                val gone = session.core.deleteProject(project.id, object : ProjectDeletionListener {
                    override fun confirm(cardId: String, projectName: String, memoryCount: UInt) {
                        main.launch { deletion = ProjectDeletion(cardId, projectName, memoryCount) }
                    }
                })
                if (gone) close()
            } finally {
                deletion = null
                deleting = false
            }
        }
    }

    fun answer(asked: ProjectDeletion, approve: Boolean) {
        if (asked.answered) return
        asked.answered = true
        session.act {
            try {
                if (approve) session.core.approve(asked.card, false) else session.core.deny(asked.card, null)
            } catch (error: Exception) {
                asked.answered = false
                throw error
            }
        }
    }
}
