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
    /** The project whose page is open over the list (projects.md, "One home for project settings"). */
    var page by mutableStateOf<String?>(null)
        private set

    /** The project being created, while its sheet is open. */
    var draft by mutableStateOf<ProjectDraft?>(null)
    var deletion by mutableStateOf<ProjectDeletion?>(null)
        private set
    private var deleting = false

    fun open(id: String) {
        page = id
    }

    fun startNew() {
        draft = ProjectDraft(session.devices.firstOrNull { it.takesChats }?.id)
    }

    fun close() {
        page = null
    }

    /** Creates it and opens a new chat in it. Its folder follows once the project has synced to its device. */
    fun create(new: ProjectDraft) {
        val device = new.device
        if (new.name.isBlank() || device == null || new.creating) return
        new.creating = true
        session.act {
            val id = try {
                session.core.createProjectWith(NewProject(new.name.trim(), "", NewProjectFolder.Elsewhere, device)).id
            } finally {
                new.creating = false
            }
            folderOnceSynced(id, device, new.path)
            repeat(50) { if (session.projects.rows.none { it.id == id }) delay(20) }
            if (draft === new) draft = null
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
