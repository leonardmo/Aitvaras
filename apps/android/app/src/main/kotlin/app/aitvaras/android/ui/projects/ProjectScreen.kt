package app.aitvaras.android.ui.projects

import android.text.format.Formatter
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.AgentChoice
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.ProjectDeletion
import app.aitvaras.android.session.ProjectSettings
import app.aitvaras.android.session.ProjectStart
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SettingValues
import app.aitvaras.android.session.approve
import app.aitvaras.android.session.needsUpdateForUpkeep
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.GlassButton
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.GroupNote
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SheetGroupTitle
import app.aitvaras.android.ui.SubPage
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.AgentSheet
import app.aitvaras.android.ui.chat.agentTitle
import app.aitvaras.android.ui.chat.hint
import app.aitvaras.android.ui.chat.runs
import app.aitvaras.android.ui.chat.symbol
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.chats.icon
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.settings.status
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.flow.filterNotNull
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.NewChatsRunOn
import uniffi.aitvaras_viewmodels.ProjectMirrors
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectSetup
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.SetupState

/** A project's page (projects.md, "One home for project settings"). Every change counts at once, on every device. */
@Composable
fun ProjectScreen(session: Session, id: String) {
    val project = session.projects.rows.firstOrNull { it.id == id }
    val scope = remember { MainScope() }
    val own = remember(id) { ProjectSettings(session.core, id, scope) }
    DisposableEffect(own) { onDispose { own.close() } }
    var renaming by remember { mutableStateOf(false) }
    SubPage(
        project?.name ?: "Project", session.projectActions::close,
        { if (project != null && !project.isGeneral) IconAction(R.drawable.sym_edit, "Rename") { renaming = true } },
    ) {
        if (project == null) item { EmptyState("This project is gone.") } else groups(session, project, own)
    }
    if (renaming && project != null) TextDialog("Rename project", project.name, 200, "Name", needsText = true, close = { renaming = false }) {
        session.act { session.core.renameProject(id, it) }
    }
    session.projectActions.deletion?.let { Deletion(session, it) }
}

/** Why nothing can be done there now. */
internal val PairedDevice.reachText get() = if (isOnline && isBlocked) "Not allowed" else row.status

private fun LazyListScope.groups(session: Session, project: ProjectRow, own: ProjectSettings) {
    val core = session.core
    item(key = "instructions") { Instructions(session, project) }
    item(key = "folders") { Folders(session, project) }
    item(key = "new chats") { StartGroup(session, project, own) }
    item(key = "review") { ReviewGroup(session, project, own) }
    val builders = session.devices.filter { it.takesChats && it.details != null }
    if (project.storage == ProjectStorage.Git || builders.isNotEmpty()) item(key = "builds") { Builds(session, project, own, builders) }
    if (!project.isGeneral) item(key = "files") { Files(session, project) }
    item(key = "servers") {
        val servers = session.servers.rows.mapNotNull { server -> server.projects.firstOrNull { it.projectId == project.id }?.let { server to it.on } }
        if (servers.isNotEmpty()) Group(title = "MCP servers") {
            for ((server, on) in servers) SwitchRow(server.name, "", on, symbol = R.drawable.sym_extension) { session.act { core.setMcpServerOn(server.id, project.id, it) } }
        }
    }
    item(key = "links") { Links(session, project) }
    item(key = "grants") {
        val grants = session.grants.rows.filter { it.projectId == project.id }
        if (grants.isNotEmpty()) Group(title = "Always allowed here") {
            for (grant in grants) ListRow(grant.tool, grant.folder?.let { "For chats on Pi, in $it" }.orEmpty(), mono = grant.folder != null) { LineButton("Remove") { session.act { core.removeGrant(grant.id) } } }
        }
    }
    if (!project.isGeneral) item(key = "delete") {
        Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            GlassButton("Delete Project…") { session.projectActions.delete(project) }
            GroupNote("Its folders and their files stay.")
        }
    }
}

@Composable
private fun Instructions(session: Session, project: ProjectRow) {
    var editing by remember { mutableStateOf(false) }
    Group(title = "Instructions") {
        ListRow(project.instructions.ifEmpty { "What every agent in this project is told" }.trim().lines().take(4).joinToString("\n").take(300), onClick = { editing = true }) { Next() }
    }
    if (editing) TextDialog("Instructions", project.instructions, 20_000, "What every agent in this project is told", lines = 6, close = { editing = false }) {
        session.act { session.core.setProjectInstructions(project.id, it) }
    }
}

@Composable
private fun Folders(session: Session, project: ProjectRow) {
    var picking by remember { mutableStateOf<PairedDevice?>(null) }
    val actions = session.projectActions
    if (session.devices.isEmpty()) return
    Group(title = "Folders") {
        for (device in session.devices) {
            val row = device.project(project.id)
            val folder = row?.folder
            val setup = row?.setup?.takeIf { device.takesChats }
            val git = project.storage == ProjectStorage.Git
            val again = setup?.let { SetupWords.again(it.state, git, copies = project.storage == ProjectStorage.OneDevice(device.id)) }
            ListRow(
                device.row.name, if (device.takesChats) folder ?: if (project.isGeneral) "Aitvaras's own" else "No folder yet" else device.reachText, symbol = device.row.symbol,
                online = device.isOnline, onClick = if (device.takesChats) ({ picking = device }) else null, below = { SetupLine(setup, git) },
            ) {
                when {
                    setup?.state == SetupState.DOWNLOADING -> CircularProgressIndicator(Modifier.size(T.Space.xl), T.Color.Text.secondary(), strokeWidth = T.Space.xxs)
                    again != null -> AitvarasButton(again, small = true) { actions.setUp(device, project.id) }
                    setup?.state == SetupState.OTHER_FILES -> AitvarasButton("Choose…", small = true) { picking = device }
                    device.isOnline && device.isBlocked -> AitvarasButton("Allow…", small = true) { session.showDevice(device) }
                    !device.takesChats -> {}
                    folder != null || project.isGeneral -> Next()
                    else -> AitvarasButton("Choose…", small = true) { picking = device }
                }
            }
        }
    }
    picking?.let { device ->
        val folder = device.project(project.id)?.folder
        Sheet("Folder on ${device.row.name}", { picking = null }) {
            FolderBrowser(device, folder) {
                picking = null
                actions.setFolder(device, project.id, it)
            }
            if (folder != null) AitvarasButton("Remove Folder", Modifier.fillMaxWidth().padding(top = T.Space.sm), ButtonKind.Destructive) {
                picking = null
                actions.removeFolder(device, project.id)
            }
        }
    }
}

@Composable
private fun StartGroup(session: Session, project: ProjectRow, own: ProjectSettings) {
    var choosing by remember { mutableStateOf<String?>(null) }
    val core = session.core
    val device = session.devices.firstOrNull { it.takesChats }
    val agent = own.agent
    fun setAgent(choice: AgentChoice?) = session.act { for ((id, json) in ProjectStart.agent(choice)) core.setSetting(id, project.id, json) }
    Group(title = "New chats") {
        ListRow("Model", onClick = { choosing = "agent" }) { Next(agent?.let { agentTitle(device, it) } ?: "Last used") }
        ListRow("Permissions", onClick = { choosing = "mode" }) { Next(own.mode?.title ?: "Last used") }
    }
    when (choosing) {
        "agent" -> AgentSheet(device, agent, { choosing = null }, ::setAgent) {
            if (agent != null) AitvarasButton("Use the Last One", Modifier.fillMaxWidth().padding(top = 14.dp)) {
                choosing = null
                setAgent(null)
            }
        }
        "mode" -> Sheet("Permissions", { choosing = null }) {
            OptionList(
                listOf(Option<ChatMode?>(null, "Last used", symbol = R.drawable.sym_history)) + listOf(ChatMode.ASK, ChatMode.AUTO).map { Option(it, it.title, it.hint, it.symbol) }, own.mode,
            ) { mode ->
                choosing = null
                session.act { ProjectStart.mode(mode)?.let { (id, json) -> core.setSetting(id, project.id, json) } }
            }
        }
    }
}

/** Who reviews what the project's chats changed (chat.md, "Review with fresh eyes"). */
@Composable
private fun ReviewGroup(session: Session, project: ProjectRow, own: ProjectSettings) {
    var choosing by remember { mutableStateOf(false) }
    val core = session.core
    val device = session.devices.firstOrNull { it.takesChats }
    val reviewer = own.reviewer
    fun setReviewer(choice: AgentChoice?) = session.act { for ((id, json) in ProjectStart.reviewer(choice)) core.setSetting(id, project.id, json) }
    Group(title = "Review") {
        ListRow("Reviewer", onClick = { choosing = true }) { Next(reviewer?.let { agentTitle(device, it) } ?: "Same as the chat") }
        own.reviewsAlways?.let { row ->
            SwitchRow(row.name, row.hint, SettingValues.bool(row.valueJson) == true) { session.act { core.setSetting(row.id, project.id, it.toString()) } }
        }
    }
    if (choosing) AgentSheet(device, reviewer, { choosing = false }, ::setReviewer) {
        if (reviewer != null) AitvarasButton("Same as the Chat", Modifier.fillMaxWidth().padding(top = T.Space.md)) {
            choosing = false
            setReviewer(null)
        }
    }
}

/** What agents' builds need here (pages.md, "Builds"). */
@Composable
private fun Builds(session: Session, project: ProjectRow, own: ProjectSettings, builders: List<PairedDevice>) {
    var editing by remember { mutableStateOf(false) }
    val hint = "Runs once in each new worktree, inside the sandbox, before the agent starts."
    Group(title = "Builds") {
        if (project.storage == ProjectStorage.Git) ListRow("Setup command", own.setup.ifEmpty { hint }, onClick = { editing = true }) { Next() }
        for (device in builders) key(device.id) {
            if (device.needsUpdateForUpkeep) ListRow("Build caches", "${device.row.name} needs an update to show this") else Caches(session, project.id, device)
        }
    }
    if (editing) TextDialog("Setup command", own.setup, 1000, "None", close = { editing = false }) {
        session.act { session.core.setSetting(ProjectStart.SETUP, project.id, SettingValues.quoted(it)) }
    }
}

/** How much agents' builds downloaded in a project on [device]. */
@Composable
private fun Caches(session: Session, project: String, device: PairedDevice) {
    val context = LocalContext.current
    var size by remember { mutableStateOf<Result<ULong>?>(null) }
    var clearing by remember { mutableStateOf(false) }
    var cleared by remember { mutableIntStateOf(0) }
    LaunchedEffect(device, cleared) {
        size = try {
            Result.success(device.core.projectCacheSize(project))
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            Result.failure(error)
        }
    }
    val bytes = size?.getOrNull()
    val hint = size?.exceptionOrNull()?.words() ?: when (bytes) {
        null -> "On ${device.row.name}"
        0uL -> "Empty on ${device.row.name}"
        else -> "${Formatter.formatShortFileSize(context, bytes.toLong())} on ${device.row.name}"
    }
    ListRow("Build caches", hint) {
        AitvarasButton("Clear", enabled = !clearing && bytes != null && bytes > 0uL, small = true) {
            clearing = true
            session.act {
                try {
                    device.core.clearProjectCaches(project)
                } finally {
                    clearing = false
                    cleared++
                }
            }
        }
    }
}

@Composable
private fun Links(session: Session, project: ProjectRow) {
    val core = session.core
    var linking by remember { mutableStateOf(false) }
    val linked = project.links.map { it.id }.toSet()
    val others = session.projects.rows.filter { it.id != project.id && it.id !in linked }
    if (linked.isEmpty() && others.isEmpty()) return
    Group(title = "Linked projects") {
        for (link in project.links) ListRow(link.name, "Chats here can read its files, not change them.", symbol = (session.projects.rows.firstOrNull { it.id == link.id }?.icon ?: AitvarasGlyph.Folder).drawable) {
            LineButton("Remove") { session.act { core.setProjectLink(project.id, link.id, false) } }
        }
        if (others.isNotEmpty()) ListRow(
            "Read another project", if (linked.isEmpty()) "Lets chats here read its files, not change them." else "", symbol = R.drawable.sym_add, onClick = { linking = true },
        ) { Next() }
    }
    if (linking) Sheet("Read another project", { linking = false }) {
        for (other in others) MenuRow(other.name, other.icon.drawable) {
            linking = false
            session.act { core.setProjectLink(project.id, other.id, true) }
        }
    }
}

/** How a folder stands, under its path (pages.md, "How a folder stands"). */
@Composable
private fun SetupLine(setup: ProjectSetup?, git: Boolean) {
    val line = setup?.let { SetupWords.line(it, git) } ?: return
    Text(line, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
}

object SetupWords {
    fun word(state: SetupState) = when (state) {
        SetupState.READY -> "Ready"
        SetupState.DOWNLOADING -> "Downloading"
        SetupState.NEEDS_SIGN_IN -> "Needs sign-in"
        SetupState.FOLDER_EMPTY -> "Folder empty"
        SetupState.WAITING_FOR_DEVICE -> "Waiting for another device"
        SetupState.OTHER_FILES -> "Other files in the folder"
        SetupState.INSIDE_REPOSITORY -> "Inside another repository"
        SetupState.FAILED -> "Didn't work"
    }

    /** The core's sentence stays whole. */
    fun line(setup: ProjectSetup, git: Boolean): String? = when {
        setup.state == SetupState.READY -> if (git) word(setup.state) else null
        setup.problem.isEmpty() -> word(setup.state)
        else -> "${word(setup.state)}. ${setup.problem}"
    }

    /** The button that gets the code or looks again; with other files, another folder is what helps. */
    fun again(state: SetupState, git: Boolean, copies: Boolean = false): String? = when (state) {
        SetupState.NEEDS_SIGN_IN, SetupState.WAITING_FOR_DEVICE, SetupState.FAILED -> "Try Again"
        SetupState.FOLDER_EMPTY -> if (copies) "Copy Files" else if (git) "Get the Code" else "Check Again"
        SetupState.READY, SetupState.DOWNLOADING, SetupState.OTHER_FILES, SetupState.INSIDE_REPOSITORY -> null
    }
}

/** An existing project's files: every change counts at once. */
@Composable
private fun Files(session: Session, project: ProjectRow) {
    val core = session.core
    var choosing by remember { mutableStateOf<FilesChoice?>(null) }
    val values = FilesValues(project.storage ?: ProjectStorage.LinkedFolder, project.runsOn ?: NewChatsRunOn.ThisDevice, project.mirrors ?: ProjectMirrors.AllDevices)
    var viewing by remember { mutableStateOf(false) }
    // The device the project lives on, while it can be used.
    val home = (values.storage as? ProjectStorage.OneDevice)?.let { only -> session.devices.firstOrNull { it.id == only.device && it.takesChats } }
    FilesGroup(session, values, home?.let { it.row.name to { viewing = true } }) { choosing = it }
    if (viewing && home != null) ProjectFilesSheet(session, home, project.id, project.name) { viewing = false }
    choosing?.let { open ->
        Sheet(open.title, { choosing = null }) {
            FilesOptions(
                session, open, values, session.devices,
                setStorage = {
                    choosing = null
                    if (it != values.storage) session.act { core.setProjectStorage(project.id, it) }
                },
                setRunsOn = {
                    choosing = null
                    if (it != values.runsOn) session.act { core.setProjectRunsOn(project.id, it) }
                },
                setMirrors = { session.act { core.setProjectMirrors(project.id, it) } },
            )
        }
    }
}

enum class FilesChoice(val title: String) { Storage("Files"), RunsOn("New chats run on"), Copies("Copies of chats") }

class FilesValues(val storage: ProjectStorage, val runsOn: NewChatsRunOn, val mirrors: ProjectMirrors)

private fun Session.deviceName(id: String) = devices.firstOrNull { it.id == id }?.row?.name ?: if (id == core.deviceId()) "This phone" else "Another device"

/** How the files reach other devices, where new chats start, and copies of chats (projects.md, "Storage modes"). */
@Composable
fun FilesGroup(session: Session, values: FilesValues, viewFiles: Pair<String, () -> Unit>? = null, choose: (FilesChoice) -> Unit) = Group(title = "Files and devices") {
    val runsOn = values.runsOn
    ListRow("Files", ProjectWords.files(values.storage, session::deviceName), onClick = { choose(FilesChoice.Storage) }) { Next() }
    viewFiles?.let { (name, open) -> ListRow("Files on $name", "Look through them and open a copy.", onClick = open) { Next() } }
    ListRow("New chats run on", if (runsOn is NewChatsRunOn.Device) session.deviceName(runsOn.device) else "The device you start them on", onClick = { choose(FilesChoice.RunsOn) }) { Next() }
    ListRow("Copies of chats", ProjectWords.mirrors(values.mirrors), onClick = { choose(FilesChoice.Copies) }) { Next() }
}

/** The options of one row of [FilesGroup], inside a sheet. [devices] can have the files. */
@Composable
fun FilesOptions(
    session: Session, choice: FilesChoice, values: FilesValues, devices: List<PairedDevice>, setStorage: (ProjectStorage) -> Unit, setRunsOn: (NewChatsRunOn) -> Unit,
    setMirrors: (ProjectMirrors) -> Unit,
) = when (choice) {
    FilesChoice.Storage -> OptionList(
        listOf<Option<ProjectStorage>>(Option(ProjectStorage.Git, "Git", ProjectWords.GIT), Option(ProjectStorage.LinkedFolder, "I sync it myself", ProjectWords.LINKED)) +
            devices.map { Option(ProjectStorage.OneDevice(it.id), "Only on ${it.row.name}", ProjectWords.ONE_DEVICE) },
        values.storage, setStorage,
    )
    FilesChoice.RunsOn -> OptionList(
        listOf<Option<NewChatsRunOn>>(Option(NewChatsRunOn.ThisDevice, "The device you start them on", "From this phone: the device the project was created on.")) +
            devices.map { Option(NewChatsRunOn.Device(it.id), it.row.name) },
        values.runsOn, setRunsOn,
    )
    FilesChoice.Copies -> Column {
        AskText("Read-only, for when the device that runs them is offline.", Modifier.padding(start = 10.dp, end = 10.dp, bottom = T.Space.md))
        val selected = (values.mirrors as? ProjectMirrors.Selected)?.devices
        OptionList(listOf<Option<ProjectMirrors>>(Option(ProjectMirrors.AllDevices, "On all devices"), Option(ProjectMirrors.Off, "Off")), values.mirrors, setMirrors)
        SheetGroupTitle("Only on")
        // Also a device that is no longer paired, so it can be taken off.
        val ids = listOf(session.core.deviceId()).filterNotNull() + session.devices.map { it.id }
        Group {
            for (id in (ids + selected.orEmpty()).distinct()) SwitchRow(session.deviceName(id), "", selected?.contains(id) ?: false) { on ->
                setMirrors(ProjectWords.toggled(selected.orEmpty(), id, on))
            }
        }
        if (selected != null && selected.size < 2) GroupNote("Include a device that's always on, like the server, so copies reach the others.")
    }
}

object ProjectWords {
    const val GIT = "Each device downloads the code by itself. Unpushed work and ignored files such as .env don't come along."
    const val LINKED = "A folder per device. Aitvaras copies nothing."
    const val ONE_DEVICE = "The files and chats stay there. Other devices can view the files."

    fun files(storage: ProjectStorage, name: (String) -> String) = when (storage) {
        is ProjectStorage.Git -> "Git"
        is ProjectStorage.LinkedFolder -> "I sync it myself"
        is ProjectStorage.OneDevice -> "Only on ${name(storage.device)}"
    }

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
private fun Deletion(session: Session, asked: ProjectDeletion) = Ask(
    "Delete “${asked.name}”?", { session.projectActions.answer(asked, approve = false) },
    confirm = {
        AitvarasButton("Delete Project", kind = ButtonKind.DestructiveConfirm, enabled = !asked.answered) { session.projectActions.answer(asked, approve = true) }
    },
) { AskText("${asked.memoryMessage} Your project folders and files stay on their devices.") }
