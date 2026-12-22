package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.ProjectDeletionListener
import uniffi.aitvaras_viewmodels.NewProject
import uniffi.aitvaras_viewmodels.NewProjectFolder
import uniffi.aitvaras_viewmodels.ProjectRow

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
    var page by mutableStateOf<ProjectPage?>(null)
        private set
    var deletion by mutableStateOf<ProjectDeletion?>(null)
        private set
    private var deleting = false

    fun open(id: String) {
        page = ProjectPage.Existing(id)
    }

    fun startNew() {
        val draft = ProjectDraft()
        session.devices.firstOrNull { it.takesChats }?.let { draft.folders[it.id] = null }
        page = ProjectPage.New(draft)
    }

    fun close() {
        page = null
    }

    /** Creates it and opens a new chat in it. Its folders follow once the project has synced to their devices. */
    fun create(draft: ProjectDraft) {
        if (draft.missing != null || draft.creating) return
        draft.creating = true
        session.act {
            val core = session.core
            val id = try {
                core.createProjectWith(NewProject(draft.name.trim(), draft.instructions, NewProjectFolder.Elsewhere)).id
            } finally {
                draft.creating = false
            }
            // The project is there from here on: what fails now can be set again on its page.
            session.act {
                for (server in session.servers.rows) {
                    val on = draft.servers[server.id] ?: continue
                    if (on != server.allProjects) core.setMcpServerOn(server.id, id, on)
                }
                if (draft.agent != null) for ((setting, json) in ProjectStart.agent(draft.agent)) core.setSetting(setting, id, json)
                if (draft.mode != null) ProjectStart.mode(draft.mode)?.let { (setting, json) -> core.setSetting(setting, id, json) }
            }
            for ((device, path) in draft.folders) folderOnceSynced(id, device, path)
            repeat(50) { if (session.projects.rows.none { it.id == id }) delay(20) }
            page = null
            session.startNewChat(id)
        }
    }

    private fun folderOnceSynced(project: String, device: String, path: String?) = main.launch {
        repeat(150) {
            val there = session.devices.firstOrNull { it.id == device } ?: return@launch
            if (there.project(project) != null) {
                setFolder(there, project, path)
                return@launch
            }
            delay(200)
        }
        val name = session.devices.firstOrNull { it.id == device }?.row?.name ?: "The device"
        session.lastError = "$name hasn't got the project yet. Choose its folder there on the project's page."
    }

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
                if (gone) page = null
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
