package app.aitvaras.android.ui.projects

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import app.aitvaras.android.R
import app.aitvaras.android.session.AgentChoice
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.ProjectDeletion
import app.aitvaras.android.session.ProjectDraft
import app.aitvaras.android.session.ProjectPage
import app.aitvaras.android.session.ProjectSettings
import app.aitvaras.android.session.ProjectStart
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.ScreenTitle
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.AgentSheet
import app.aitvaras.android.ui.chat.LineButton
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.settings.status
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.MainScope
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.ProjectMirrors
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStorage

/**
 * The project page: the same groups for a project being created and for its
 * settings afterwards. A new one stays a draft until Create Project; an
 * existing one changes at once, on every device.
 */
@Composable
fun ProjectScreen(session: Session, page: ProjectPage) {
    BackHandler { session.projectActions.close() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        when (page) {
            is ProjectPage.New -> {
                ScreenTitle("New project", back = session.projectActions::close)
                Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) { NewGroups(session, page.draft) }
                Column(Modifier.padding(T.Space.lg)) {
                    page.draft.missing?.let { Text(it, Modifier.padding(bottom = T.Space.sm), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
                    AitvarasButton("Create Project", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = page.draft.missing == null && !page.draft.creating) {
                        session.projectActions.create(page.draft)
                    }
                }
            }
            is ProjectPage.Existing -> {
                val project = session.projects.rows.firstOrNull { it.id == page.id }
                ScreenTitle(project?.name ?: "Project", back = session.projectActions::close)
                if (project == null) EmptyState("This project is gone.")
                else Column(Modifier.verticalScroll(rememberScrollState())) { Groups(session, project) }
            }
        }
    }
    session.projectActions.deletion?.let { Deletion(session, it) }
}

@Composable
private fun NameGroup(name: String, instructions: String, fixedName: Boolean, setName: (String) -> Unit, setInstructions: (String) -> Unit) {
    var editing by remember { mutableStateOf<String?>(null) }
    GroupTitle("Project")
    ListRow("Name", if (fixedName) "General keeps its name." else name.ifEmpty { "Not set" }, onClick = if (fixedName) null else ({ editing = "name" }))
    ListRow("Instructions", instructions.ifEmpty { "What every agent in this project is told. Optional." }.lineSequence().first().take(120), onClick = { editing = "instructions" })
    when (editing) {
        "name" -> TextDialog("Name", name, 200, close = { editing = null }) { if (it.isNotEmpty() && it != name) setName(it) }
        "instructions" -> TextDialog("Instructions", instructions, 20_000, "What every agent in this project is told", lines = 6, close = { editing = null }) {
            if (it != instructions) setInstructions(it)
        }
    }
}

@Composable
private fun StartGroup(session: Session, agent: AgentChoice?, mode: ChatMode?, setAgent: (AgentChoice?) -> Unit, setMode: (ChatMode?) -> Unit) {
    var choosing by remember { mutableStateOf<String?>(null) }
    GroupTitle("New chats start with")
    ListRow("Agent", agent?.let { listOf(it.agent.title, it.model).filter(String::isNotEmpty).joinToString(" ") } ?: "The one you used last", onClick = { choosing = "agent" }) {
        if (agent != null) LineButton("Use the Last One") { setAgent(null) }
    }
    ListRow("Permissions", mode?.title ?: "The ones you used last", onClick = { choosing = "mode" })
    when (choosing) {
        "agent" -> AgentSheet(session.devices.firstOrNull { it.takesChats }, agent, { choosing = null }, setAgent)
        "mode" -> Sheet("Permissions", { choosing = null }) {
            OptionList(listOf(Option<ChatMode?>(null, "Last used"), Option(ChatMode.ASK, ChatMode.ASK.title), Option(ChatMode.AUTO, ChatMode.AUTO.title)), mode) {
                choosing = null
                setMode(it)
            }
        }
    }
}

@Composable
private fun NewGroups(session: Session, draft: ProjectDraft) {
    var picking by remember { mutableStateOf<PairedDevice?>(null) }
    val name = draft.name.trim()
    NameGroup(draft.name, draft.instructions, fixedName = false, { draft.name = it }, { draft.instructions = it })
    GroupTitle("Folders")
    for (device in session.devices) {
        val has = draft.folders.containsKey(device.id)
        val hint = if (has) draft.folders[device.id] ?: "~/Aitvaras/Projects/$name" else if (device.takesChats) "No folder" else device.reach
        ListRow(device.row.name, hint, onClick = if (device.takesChats) ({ picking = device }) else null) {
            if (has) LineButton("Remove") { draft.folders.remove(device.id) }
            else if (device.takesChats) LineButton("Use Default") { draft.folders[device.id] = null }
        }
    }
    val servers = session.servers.rows
    if (servers.isNotEmpty()) {
        GroupTitle("MCP servers")
        for (server in servers) SwitchRow(server.name, "", draft.servers[server.id] ?: server.allProjects) { draft.servers[server.id] = it }
    }
    StartGroup(session, draft.agent, draft.mode, { draft.agent = it }, { draft.mode = it })
    picking?.let { device ->
        FolderSheet(device, name.ifEmpty { "the project" }, draft.folders[device.id], { picking = null }) { draft.folders[device.id] = it }
    }
}

/** Why nothing can be done there now. */
private val PairedDevice.reach get() = if (isOnline && isBlocked) "Not allowed" else row.status

@Composable
private fun Groups(session: Session, project: ProjectRow) {
    val core = session.core
    val scope = remember { MainScope() }
    val own = remember(project.id) { ProjectSettings(core, project.id, scope) }
    DisposableEffect(own) { onDispose { own.close() } }
    var picking by remember { mutableStateOf<PairedDevice?>(null) }
    var linking by remember { mutableStateOf(false) }
    val actions = session.projectActions

    NameGroup(
        project.name, project.instructions, project.isGeneral,
        { session.act { core.renameProject(project.id, it) } }, { session.act { core.setProjectInstructions(project.id, it) } },
    )
    GroupTitle("Folders")
    for (device in session.devices) {
        val folder = device.project(project.id)?.folder
        ListRow(
            device.row.name, if (device.takesChats) folder ?: if (project.isGeneral) "Aitvaras's own" else "No folder" else device.reach,
            onClick = if (device.takesChats) ({ picking = device }) else null,
        ) {
            when {
                device.isOnline && device.isBlocked -> LineButton("Allow…") { session.showDevice(device) }
                !device.takesChats -> {}
                folder != null -> LineButton("Remove") { actions.removeFolder(device, project.id) }
                !project.isGeneral -> LineButton("Use Default") { actions.setFolder(device, project.id, null) }
            }
        }
    }
    if (!project.isGeneral) Files(session, project)
    StartGroup(
        session, own.agent, own.mode,
        { choice -> session.act { for ((id, json) in ProjectStart.agent(choice)) core.setSetting(id, project.id, json) } },
        { mode -> session.act { ProjectStart.mode(mode)?.let { (id, json) -> core.setSetting(id, project.id, json) } } },
    )
    val servers = session.servers.rows.mapNotNull { server -> server.projects.firstOrNull { it.projectId == project.id }?.let { server to it.on } }
    if (servers.isNotEmpty()) {
        GroupTitle("MCP servers")
        for ((server, on) in servers) SwitchRow(server.name, "", on) { session.act { core.setMcpServerOn(server.id, project.id, it) } }
    }
    val linked = project.links.map { it.id }.toSet()
    val others = session.projects.rows.filter { it.id != project.id && it.id !in linked }
    if (linked.isNotEmpty() || others.isNotEmpty()) {
        GroupTitle("Linked projects")
        for (link in project.links) ListRow(link.name, "Chats here can read its files, not change them.") {
            LineButton("Remove") { session.act { core.setProjectLink(project.id, link.id, false) } }
        }
        if (others.isNotEmpty()) ListRow(
            "Read another project", if (linked.isEmpty()) "Lets chats here read its files, not change them." else "", symbol = R.drawable.sym_add,
            onClick = { linking = true },
        )
    }
    val grants = session.grants.rows.filter { it.projectId == project.id }
    if (grants.isNotEmpty()) {
        GroupTitle("Always allowed here")
        for (grant in grants) ListRow(grant.tool) { LineButton("Remove") { session.act { core.removeGrant(grant.id) } } }
    }
    if (!project.isGeneral) Box(Modifier.padding(T.Space.lg)) {
        Column {
            AitvarasButton("Delete Project…", Modifier.fillMaxWidth(), ButtonKind.Destructive) { actions.delete(project) }
            Text("Its folders and their files stay.", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
    picking?.let { device ->
        FolderSheet(device, project.name, device.project(project.id)?.folder, { picking = null }) { actions.setFolder(device, project.id, it) }
    }
    if (linking) Sheet("Read another project", { linking = false }) {
        for (other in others) ListRow(other.name, symbol = R.drawable.sym_folder, onClick = {
            linking = false
            session.act { core.setProjectLink(project.id, other.id, true) }
        })
    }
}

/** How the files reach other devices, where new chats start, and copies of chats (projects.md, "Storage modes"). */
@Composable
private fun Files(session: Session, project: ProjectRow) {
    val core = session.core
    var choosing by remember { mutableStateOf<String?>(null) }
    val storage = project.storage ?: ProjectStorage.LinkedFolder
    val runsOn = project.runsOn ?: NewChatsRunOn.ThisDevice
    val mirrors = project.mirrors ?: ProjectMirrors.AllDevices
    fun name(id: String) = session.devices.firstOrNull { it.id == id }?.row?.name ?: if (id == core.deviceId()) "This phone" else "Another device"
    GroupTitle("Files and devices")
    ListRow(
        "Files",
        when (storage) {
            is ProjectStorage.LinkedFolder -> "Linked folder: one per device, which you keep in sync."
            is ProjectStorage.Git -> "Git: each device has its own clone. A chat's branch moves with it."
            is ProjectStorage.OneDevice -> "Only on ${name(storage.device)}"
        },
        onClick = { choosing = "files" },
    )
    ListRow("New chats run on", (runsOn as? NewChatsRunOn.Device)?.let { name(it.device) } ?: "The device you start them on", onClick = { choosing = "runs" })
    ListRow("Copies of chats", ProjectWords.mirrors(mirrors), onClick = { choosing = "copies" })
    when (choosing) {
        "files" -> Sheet("Files", { choosing = null }) {
            OptionList(
                listOf<Option<ProjectStorage>>(Option(ProjectStorage.LinkedFolder, "Linked folder"), Option(ProjectStorage.Git, "Git")) +
                    session.devices.map { Option(ProjectStorage.OneDevice(it.id), "Only on ${it.row.name}") },
                storage,
            ) {
                choosing = null
                if (it != storage) session.act { core.setProjectStorage(project.id, it) }
            }
        }
        "runs" -> Sheet("New chats run on", { choosing = null }) {
            OptionList(
                listOf<Option<NewChatsRunOn>>(Option(NewChatsRunOn.ThisDevice, "The device you start them on", "From this phone: the first one that can be reached.")) +
                    session.devices.map { Option(NewChatsRunOn.Device(it.id), it.row.name) },
                runsOn,
            ) {
                choosing = null
                if (it != runsOn) session.act { core.setProjectRunsOn(project.id, it) }
            }
        }
        "copies" -> Sheet("Copies of chats", { choosing = null }) {
            Text(
                "Read-only, for when the device that runs them is offline.", Modifier.padding(horizontal = T.Space.lg), color = T.Color.Text.secondary(),
                style = TypeRole.Footnote.style(),
            )
            fun set(to: ProjectMirrors) = session.act { core.setProjectMirrors(project.id, to) }
            val selected = (mirrors as? ProjectMirrors.Selected)?.devices
            OptionList(listOf<Option<ProjectMirrors>>(Option(ProjectMirrors.AllDevices, "On all devices"), Option(ProjectMirrors.Off, "Off")), mirrors) { set(it) }
            GroupTitle("Only on")
            // Also a device that is no longer paired, so it can be taken off.
            val ids = listOf(core.deviceId()).filterNotNull() + session.devices.map { it.id }
            for (id in (ids + selected.orEmpty()).distinct()) SwitchRow(name(id), "", selected?.contains(id) ?: false) { on ->
                set(ProjectWords.toggled(selected.orEmpty(), id, on))
            }
            if (selected != null && selected.size < 2) Text(
                "Include a device that's always on, like the server, so copies reach the others.", Modifier.padding(horizontal = T.Space.lg),
                color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            )
        }
    }
}

object ProjectWords {
    fun mirrors(mirrors: ProjectMirrors) = when (mirrors) {
        is ProjectMirrors.AllDevices -> "On all devices"
        is ProjectMirrors.Off -> "Off"
        is ProjectMirrors.Selected -> if (mirrors.devices.size == 1) "On 1 device" else "On ${mirrors.devices.size} devices"
    }

    /** With none left there are no copies, which is Off. */
    fun toggled(selected: List<String>, id: String, on: Boolean): ProjectMirrors {
        val next = selected.filter { it != id } + if (on) listOf(id) else emptyList()
        return if (next.isEmpty()) ProjectMirrors.Off else ProjectMirrors.Selected(next)
    }
}

/** Not answered by a swipe or Back: those only leave the question open on the core, so they mean Cancel. */
@Composable
private fun Deletion(session: Session, asked: ProjectDeletion) = AlertDialog(
    onDismissRequest = { session.projectActions.answer(asked, approve = false) },
    title = { Text("Delete “${asked.name}”?", style = TypeRole.Title3.style(T.FontWeight.semibold)) },
    text = { Text("${asked.memoryMessage} Your project folders and files stay on their devices.", style = TypeRole.Body.style()) },
    confirmButton = {
        AitvarasButton("Delete Project", kind = ButtonKind.DestructiveConfirm, enabled = !asked.answered) { session.projectActions.answer(asked, approve = true) }
    },
    dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain, enabled = !asked.answered) { session.projectActions.answer(asked, approve = false) } },
)
