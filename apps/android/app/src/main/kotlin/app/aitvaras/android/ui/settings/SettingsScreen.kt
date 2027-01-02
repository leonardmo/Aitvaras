package app.aitvaras.android.ui.settings

import android.content.Intent
import android.provider.Settings
import androidx.activity.compose.LocalActivity
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.LifecycleResumeEffect
import app.aitvaras.android.R
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.StayConnected
import app.aitvaras.android.device.Trust
import app.aitvaras.android.session.AccessRequest
import app.aitvaras.android.session.ActivityClearing
import app.aitvaras.android.session.AgentChoice
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.Explainers
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SettingValues
import app.aitvaras.android.session.chatAgent
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.Backdrop
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.GlassButton
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MotionScale
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.PageSearch
import app.aitvaras.android.ui.PlacePage
import app.aitvaras.android.ui.ROW_INSET
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SubPage
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.Tile
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.AskCard
import app.aitvaras.android.ui.chat.CardButton
import app.aitvaras.android.ui.chat.CardTone
import app.aitvaras.android.ui.chat.agentTitle
import app.aitvaras.android.ui.chat.hint
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.diagonal
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.group
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.pairing.AddDevicePage
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.AccessAskCard
import uniffi.aitvaras_viewmodels.AccessAskLine
import uniffi.aitvaras_viewmodels.AccessLine
import uniffi.aitvaras_viewmodels.AccessRow
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.WaitingDevice
import uniffi.aitvaras_viewmodels.accessAskCard
import uniffi.aitvaras_viewmodels.accessLines

/**
 * Settings (settings-and-empty-states.md): the four places' list, or the
 * [page] that is open. Every setting comes from the core's registry; the
 * phone leaves out what only a Mac or a server does.
 */
@Composable
fun SettingsScreen(session: Session, page: String?) {
    val leave = { session.settingsPage = null }
    when (page) {
        null -> Pages(session) { session.settingsPage = it }
        CHATS -> RegistryPage(session, "Chats", listOf(SettingsPage.CHATS), leave)
        DICTATION -> SubPage("Dictation", leave) {
            for (row in session.settings.rows.filter { it.page == SettingsPage.DICTATION }) item(key = row.id) { WordsGroup(row, row.id == session.markedSetting) { session.set(row, it) } }
        }
        PERMISSIONS -> Permissions(session, leave)
        PHONE -> RegistryPage(session, "This phone", listOf(SettingsPage.DEVICE, SettingsPage.APPEARANCE), leave, { UpdateGroup(session.updates) }) {
            session.dictation.view?.model?.let { model -> item(key = "dictation") { DictationGroup(session.dictation, model) } }
            item(key = "files") {
                val receive = session.settings.rows.firstOrNull { it.id == RECEIVE_FILES }
                FilesGroup(session, null, receive, session.markedSetting == RECEIVE_FILES) { json -> receive?.let { session.set(it, json) } }
            }
            item(key = "activity") { ActivityRetention(session.activityClearing, session.markedSetting == SettingsSearch.ACTIVITY) }
        }
        ADD_DEVICE -> AddDevicePage(session, leave)
        SERVERS -> ServersPage(session, leave)
        else -> DevicePage(session, session.devices.firstOrNull { it.id == page }, leave)
    }
}

internal const val CHATS = "chats"
internal const val DICTATION = "dictation"
private const val DEVICE_NAME = "device.name"
private const val NOTIFICATIONS = "device.notifications"
internal const val PERMISSIONS = "permissions"
internal const val PHONE = Session.PHONE_PAGE
internal const val SERVERS = "servers"
internal const val ADD_DEVICE = "add-device"

@Composable
private fun Pages(session: Session, open: (String) -> Unit) {
    var query by rememberSaveable { mutableStateOf<String?>(null) }
    val list = rememberLazyListState()
    PlacePage("Settings", {
        IconAction(R.drawable.sym_search, "Search settings", size = T.Icon.frameMd) {
            // Without the last hit's mark, so that finding it again scrolls to it again.
            session.openSettings(null)
            query = if (query == null) "" else null
        }
    }, list) {
        query?.let { typed -> item(key = "search") { PageSearch(typed, "Search settings", { query = null }) { query = it } } }
        val typed = query?.trim().orEmpty()
        if (typed.isEmpty()) return@PlacePage places(session, open)
        val hits = SettingsSearch.hits(session, typed)
        if (hits.isEmpty()) item(key = "none") { EmptyState("No settings match.") }
        else item(key = "hits") {
            Group { for (hit in hits) ListRow(hit.title, hit.place, onClick = {
                query = null
                hit.open()
            }) { Next() } }
        }
    }
    // The backdrop is the last thing on this page.
    val marked = session.markedSetting
    LaunchedEffect(marked) { if (marked != null) list.scrollToItem((list.layoutInfo.totalItemsCount - 1).coerceAtLeast(0)) }
}

private fun LazyListScope.places(session: Session, open: (String) -> Unit) {
    items(session.group.waiting, key = { "waiting ${it.id}" }) {
        Box(Modifier.animateItem().padding(bottom = T.Space.xl)) { JoinCard(session, it) }
    }
    items(session.accessAsks, key = { "asks ${it.device.id} ${it.row.device}" }) {
        Box(Modifier.animateItem().padding(bottom = T.Space.xl)) { AccessRequestCard(session, it) }
    }
    item(key = "devices") {
        Group(title = "Devices") {
            for (device in session.devices) ListRow(
                device.row.name, device.running ?: device.row.status, symbol = device.row.symbol, online = device.isOnline,
                onClick = { open(device.id) },
            ) { Next() }
            ListRow("This phone", "Notifications, appearance", symbol = R.drawable.sym_mobile, onClick = { open(PHONE) }) { Next() }
            ListRow("Add device", symbol = R.drawable.sym_add, onClick = { open(ADD_DEVICE) }) { Next() }
        }
    }
    item(key = "all devices") {
        val grants = session.grants.rows.size
        val servers = session.servers.rows.count { server -> server.projects.any { it.on } }
        Group(title = "All devices") {
            ListRow("Chats", startsWith(session), symbol = R.drawable.sym_chat_bubble, onClick = { open(CHATS) }) { Next() }
            ListRow("Dictation", "Your words", symbol = R.drawable.sym_mic, onClick = { open(DICTATION) }) { Next() }
            ListRow("Permissions", if (grants == 0) "Nothing allowed for good" else "$grants allowed for good", symbol = R.drawable.sym_shield, onClick = { open(PERMISSIONS) }) { Next() }
            ListRow("MCP servers", if (servers == 0) "None on" else "$servers on", symbol = R.drawable.sym_auto_awesome, onClick = { open(SERVERS) }) { Next() }
        }
    }
    session.settings.rows.firstOrNull { it.id == Backdrop.SETTING }?.let { row -> item(key = "backdrop") { Backdrops(session, row) } }
}

/** "Opus, Medium, Auto": what new chats start with. */
@Composable
private fun startsWith(session: Session): String {
    val rows = session.settings.rows
    fun value(id: String) = rows.firstOrNull { it.id == id }?.let { SettingValues.string(it.valueJson) }.orEmpty()
    val agent = chatAgent(value("chats.agent"))
    val model = agentTitle(session.devices.firstOrNull { it.takesChats }, AgentChoice(agent, value("chats.model"), value("chats.effort")))
    return listOf(model, SettingValues.title(value("chats.mode"))).filter { it.isNotEmpty() }.joinToString(", ")
}

/** "Running 2 chats", as on the Mac (settings-and-empty-states.md, "Device and service rows"). */
private val PairedDevice.running: String?
    get() = chats.rows.count { it.state == ChatState.RUNNING && !it.archived }.takeIf { it > 0 && isCurrent }?.let { if (it == 1) "Running 1 chat" else "Running $it chats" }

/** This phone's gradient; each device has its own. */
@Composable
private fun Backdrops(session: Session, row: SettingRow) = Group(title = "Backdrop") {
    val chosen = SettingValues.string(row.valueJson)
    val custom = Backdrop.custom(session.settings.rows)
    val swatches = Backdrop.entries.map { Triple(it.id, it.name, it.colors()) } + listOfNotNull(custom?.let { Triple(Backdrop.OWN, "Custom", it) })
    Marked(session.markedSetting == Backdrop.SETTING) { FlowRow(
        Modifier.fillMaxWidth().heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = 15.dp, vertical = T.Space.xs).selectableGroup(), Arrangement.SpaceBetween,
        Arrangement.Center,
    ) {
        for ((id, name, colors) in swatches) Box(
            Modifier.size(T.Control.touch).clip(CircleShape).selectable(id == chosen, role = Role.RadioButton) { session.set(row, SettingValues.quoted(id)) }
                .semantics { contentDescription = name },
            contentAlignment = Alignment.Center,
        ) {
            val ring = if (id == chosen) Modifier.border(2.dp, T.Color.Line.focus(), CircleShape) else Modifier
            Box(Modifier.size(38.dp).background(colors.diagonal(), CircleShape).then(ring))
        }
    } }
    if (chosen == Backdrop.OWN) session.settings.rows.firstOrNull { it.id == SettingsSearch.COLORS }?.let { colors ->
        Marked(session.markedSetting == colors.id) { Column { BackdropColors(colors) { json -> session.set(colors, json) } } }
    }
}

val DeviceRow.symbol: Int
    @DrawableRes get() = if (hasScreen == false) R.drawable.sym_dns else R.drawable.sym_laptop_mac

/** How it's reached. A device this phone can't reach itself still syncs, through the server. */
val DeviceRow.status: String
    get() = when (link) {
        DeviceLink.ONLINE -> "Online"
        DeviceLink.OFFLINE -> syncsThrough?.let { "Syncs through $it" } ?: "Offline"
        DeviceLink.CONNECTING -> "Connecting…"
        DeviceLink.UPDATE_NEEDED -> if (newer) "This phone needs an update" else "Needs an update"
    }

/** Its page then leads to this phone's own update. */
internal val DeviceRow.needsThisPhoneNewer get() = link == DeviceLink.UPDATE_NEEDED && newer || unread

/** Said of a device that sends something this version can't read. */
val DeviceRow.unreadNotice: String? get() = if (unread) "Update this phone to see everything from $name" else null

/**
 * Why a device's settings can't be changed now, or what to do about it. One that syncs through a server but can't be
 * reached from here may only be asleep: the phone can't tell that from a network that keeps the two apart.
 */
val DeviceRow.outOfReach: String?
    get() = if (link == DeviceLink.UPDATE_NEEDED) {
        if (newer) "$name runs a newer version. Update this phone to sync with it." else "$name runs an older version and syncs nothing until it's updated there."
    } else if (link != DeviceLink.OFFLINE) null
    else if (syncsThrough == null) "Its settings can be changed when it's back." else
        "It's off or asleep, or this phone can't reach it. For a Mac that's awake, put both on the same network or VPN. Then check on the Mac, in Settings on its own page, that this phone may use it and that it's reachable on that network. Phones can't be used from here."

/** What does something on a phone. Updating on its own (Android always asks), the Mac's backdrop and its shortcuts don't. */
fun SettingRow.isForPhone() = id !in setOf(
    "device.updates.automatic", "device.notifications.sound",
    // The backdrop has its own swatches.
    Backdrop.SETTING, "appearance.backdropColors", "appearance.chatTextSize",
) && when (control) {
    is SettingControl.Toggle, is SettingControl.Choice, is SettingControl.Text -> true
    is SettingControl.ColorPair, is SettingControl.Addresses, is SettingControl.Port, is SettingControl.Words, is SettingControl.Action -> false
}

/** The core names the Mac's setting; Android calls it something else. */
private fun SettingRow.onPhone() = if (id == MotionScale.SETTING) copy(name = "Always play animations", hint = "Also when Android is set to remove animations") else this

@Composable
private fun RegistryPage(session: Session, title: String, pages: List<SettingsPage>, back: () -> Unit, second: (@Composable () -> Unit)? = null, more: LazyListScope.() -> Unit = {}) {
    val rows = pages.flatMap { page -> session.settings.rows.filter { it.page == page && it.isForPhone() && it.id != RECEIVE_FILES } }.map { it.onPhone() }
    val list = rememberLazyListState()
    val marked = session.markedSetting
    val group = rows.map { it.group }.distinct().indexOf(rows.firstOrNull { it.id == marked }?.group)
    // Its group first, which may not be on the screen yet; the row itself then moves into view. The title comes before the groups.
    LaunchedEffect(marked, rows.isEmpty()) {
        if (group >= 0) list.scrollToItem(group + if (group > 0 && second != null) 2 else 1) else if (marked != null) list.scrollToItem((list.layoutInfo.totalItemsCount - 1).coerceAtLeast(0))
    }
    SubPage(title, back, list = list) {
        if (rows.isEmpty()) item(key = "empty") { EmptyState("Nothing to set here yet") }
        val explainers = session.devices.firstOrNull { it.takesChats }
        val (first, rest) = if (second == null) emptyList<SettingRow>() to rows else rows.partition { it.group == rows.first().group }
        registry(first, marked = marked, explainers = explainers, thisPhone = true) { row, json -> session.set(row, json) }
        second?.let { item(key = "second") { it() } }
        registry(rest, marked = marked, explainers = explainers, thisPhone = true) { row, json -> session.set(row, json) }
        more()
    }
}

private fun LazyListScope.registry(rows: List<SettingRow>, enabled: Boolean = true, marked: String? = null, explainers: PairedDevice? = null, thisPhone: Boolean = false, change: (SettingRow, String) -> Unit) {
    for ((group, inside) in rows.groupBy { it.group }) item(key = "group $group") {
        Group(title = group) { for (row in inside) key(row.id) {
            if (row.id == NOTIFICATIONS && thisPhone) NotificationsRefused()
            val agent = Explainers.agent(row.id)
            Marked(row.id == marked) {
                if (agent != null) Explainer(row, agent, Explainers.models(explainers, agent), enabled) { json -> change(row, json) }
                else SettingControlRow(row, enabled) { json -> change(row, json) }
            }
            if (row.id == Session.STAY_CONNECTED && SettingValues.bool(row.valueJson) == true) BatterySaving()
        } }
    }
}

/** Above the switch: Android itself keeps notifications back. It asks once at most, and never says so again. */
@Composable
internal fun NotificationsRefused() {
    val context = LocalContext.current
    var kept by remember { mutableStateOf(PhoneNotifier.keptBack(context)) }
    LifecycleResumeEffect(Unit) {
        kept = PhoneNotifier.keptBack(context)
        onPauseOrDispose {}
    }
    kept?.let { (label, hint) -> ListRow(label, hint) {
        LineButton("Open settings") {
            context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
        }
    } }
}

/** Below "Stay connected": what helps on a phone that stops apps while it sleeps. Gone once it's allowed. */
@Composable
private fun BatterySaving() {
    val activity = LocalActivity.current ?: return
    var allowed by remember { mutableStateOf(StayConnected.isUnrestricted(activity)) }
    LifecycleResumeEffect(Unit) {
        allowed = StayConnected.isUnrestricted(activity)
        onPauseOrDispose {}
    }
    if (!allowed) ListRow("Battery saving", "Some phones stop apps while they sleep. If news comes late, let Aitvaras go on.") {
        LineButton("Allow") { StayConnected.askUnrestricted(activity) }
    }
}

/** Clear old entries of this phone's log (docs/features/settings-and-proposals.md, "Activity retention"). */
@Composable
internal fun ActivityRetention(clearing: ActivityClearing, marked: Boolean = false) {
    var days by rememberSaveable { mutableIntStateOf(30) }
    var choosing by remember { mutableStateOf(false) }
    Group(title = "Activity") {
        Marked(marked) {
            ListRow("Clear entries older than", "Removes them from this phone's activity log and search for good.", onClick = { choosing = true }) { Next("$days days") }
        }
        ListRow("Clear entries", clearing.result.orEmpty()) {
            AitvarasButton("Clear…", kind = ButtonKind.Destructive, enabled = !clearing.busy, small = true) { clearing.start(days.toUInt()) }
        }
    }
    if (choosing) Sheet("Clear entries older than", { choosing = false }) {
        OptionList(ActivityClearing.AGES.map { Option(it.toInt(), "$it days") }, days) {
            choosing = false
            days = it
        }
    }
    clearing.question?.let { question ->
        Ask(
            "Clear entries?", { clearing.answer(false) },
            confirm = { AitvarasButton("Clear Entries", kind = ButtonKind.DestructiveConfirm) { clearing.answer(true) } },
        ) { AskText(question.summary) }
    }
}

/** Which model explains one agent's commands: off, on and the model in one list. */
@Composable
private fun Explainer(row: SettingRow, agent: ChatAgent, models: List<Pair<String, String>>, enabled: Boolean, change: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val value = SettingValues.string(row.valueJson).orEmpty()
    val options = Explainers.options(agent, value, models)
    ListRow(row.name, row.hint, onClick = if (enabled) ({ open = true }) else null) { Next(options.first { it.first == value }.second) }
    if (open) Sheet(row.name, { open = false }) {
        OptionList(options.map { (id, name) -> Option(id, name) }, value) {
            open = false
            if (it != value) change(SettingValues.quoted(it))
        }
    }
}

@Composable
private fun SettingControlRow(row: SettingRow, enabled: Boolean, change: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    when (val control = row.control) {
        is SettingControl.Toggle -> SwitchRow(row.name, row.hint, SettingValues.bool(row.valueJson) ?: false, enabled) { change(it.toString()) }
        is SettingControl.Choice -> {
            val value = SettingValues.string(row.valueJson).orEmpty()
            ListRow(row.name, row.hint, onClick = if (enabled) ({ open = true }) else null) { Next(SettingValues.title(value)) }
            if (open) Sheet(row.name, { open = false }) {
                OptionList(control.choices.map { Option(it, SettingValues.title(it)) }, value) {
                    open = false
                    if (it != value) change(SettingValues.quoted(it))
                }
            }
        }
        is SettingControl.Text -> {
            val value = SettingValues.string(row.valueJson).orEmpty()
            ListRow(row.name, row.hint, onClick = if (enabled) ({ open = true }) else null) { Next(value.ifEmpty { if (row.id == DEVICE_NAME) "From the system" else "Default" }) }
            if (open) TextDialog(row.name, value, control.maxLength.toInt(), if (row.id == DEVICE_NAME) "The system's name" else "Agent's default", close = { open = false }) { change(SettingValues.quoted(it)) }
        }
        else -> {}
    }
}

@Composable
private fun Permissions(session: Session, back: () -> Unit) {
    var adding by remember { mutableStateOf(false) }
    SubPage("Permissions", back) { permissions(session) { adding = true } }
    if (adding) Sheet("Allow a command", { adding = false }) { AllowCommand(session) { adding = false } }
}

private fun LazyListScope.permissions(session: Session, add: () -> Unit) {
    val grants = session.grants.rows
    if (grants.isEmpty()) item(key = "empty") { EmptyState("Nothing yet", "Always Allow on a card adds it here.") }
    for ((project, inside) in grants.groupBy { it.projectId }) group("project $project", inside.first().projectName, inside, { it.id }) { grant ->
        ListRow(grant.tool, grant.folder?.let { "For chats on Pi, in $it" } ?: "Always allowed", mono = grant.folder != null) { LineButton("Remove") { session.act { session.core.removeGrant(grant.id) } } }
    }
    if (grants.any { it.folder != null }) item(key = "note") {
        Text(
            "An allowed command can still do anything the sandbox allows: the agent can change the files it runs.",
            Modifier.padding(bottom = T.Space.xl), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
        )
    }
    item(key = "allow") { GlassButton("Allow Command…", kind = ButtonKind.Plain, onClick = add) }
}

/** A device's page starts with how it is doing. */
@Composable
private fun DevicePage(session: Session, device: PairedDevice?, back: () -> Unit) {
    var unpairing by remember { mutableStateOf(false) }
    SubPage(device?.row?.name ?: "Device", back) {
        if (device == null) {
            item { EmptyState("This device is no longer paired.") }
            return@SubPage
        }
        val online = device.isOnline
        item(key = "state") { DeviceState(device) }
        if (device.row.needsThisPhoneNewer) item(key = "update") {
            Box(Modifier.padding(bottom = T.Space.xl)) { GlassButton("Update This Phone…", kind = ButtonKind.Plain) { session.updateThisPhone(PHONE) } }
        }
        registry(device.settings.rows.filter { it.id == DEVICE_NAME }, online) { row, json -> session.act { device.core.setSetting(row.id, json) } }
        if (device.takesChats) item(key = "agents") { AgentRows(session, device) }
        if (device.takesChats) item(key = "agent versions") { AgentVersions(session, device) }
        if (device.takesChats) item(key = "model servers") { ModelServers(session, device) }
        if (device.takesChats) item(key = "web search") { WebSearch(session, device) }
        val access = device.details?.access.orEmpty()
        if (online && access.isNotEmpty()) item(key = "access") {
            Access(session, device, access)
        }
        // Appearance belongs to the screen in front of the user.
        val rows = device.settings.rows.filter {
            it.page != SettingsPage.APPEARANCE && (it.control is SettingControl.Toggle || it.control is SettingControl.Choice || it.control is SettingControl.Text)
        }
        item(key = "files") {
            FilesGroup(session, device, rows.firstOrNull { it.id == RECEIVE_FILES }) { json -> session.act { device.core.setSetting(RECEIVE_FILES, json) } }
        }
        registry(rows.filter { it.id != DEVICE_NAME && it.id != RECEIVE_FILES }, online) { row, json -> session.act { device.core.setSetting(row.id, json) } }
        item(key = "unpair") { GlassButton("Unpair…") { unpairing = true } }
    }
    if (unpairing && device != null) Ask(
        "Unpair ${device.row.name}?", { unpairing = false },
        confirm = {
            AitvarasButton("Unpair", kind = ButtonKind.DestructiveConfirm) {
                unpairing = false
                back()
                session.act { session.core.unpair(device.id) }
            }
        },
    ) { AskText("It can't reach this phone or your chats until you pair it again.") }
}

@Composable
private fun DeviceState(device: PairedDevice) = Column(
    Modifier.fillMaxWidth().padding(top = T.Space.xs, bottom = T.Space.xl), Arrangement.spacedBy(2.dp), Alignment.CenterHorizontally,
) {
    Tile(device.row.symbol, Modifier.padding(bottom = T.Space.sm), device.isOnline, 76.dp, 32.dp, raised = true)
    Text(device.row.status, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold), textAlign = TextAlign.Center)
    (device.row.outOfReach ?: device.row.unreadNotice?.let { "$it." })?.let {
        Text(it, Modifier.padding(horizontal = T.Space.lg), color = T.Color.Text.secondary(), style = TypeRole.Body.style(), textAlign = TextAlign.Center)
    }
    val more = listOfNotNull(device.running, device.row.appVersion?.let { "version $it" }).joinToString(", ").replaceFirstChar { it.uppercase() }
    if (more.isNotEmpty()) Text(more, color = T.Color.Text.secondary(), style = TypeRole.Body.style(), textAlign = TextAlign.Center)
}

/** "May use this device" (D35, devices-and-sign-in.md): the core's words, the switches, and asking for a yes. */
@Composable
private fun Access(session: Session, device: PairedDevice, rows: List<AccessRow>) {
    val activity = LocalActivity.current as? FragmentActivity ?: return
    var asking by remember { mutableStateOf(false) }
    val lines = remember(rows, device.row.name) { accessLines(rows, session.core.deviceId().orEmpty(), "phone", device.row.name) }
    AccessGroup(
        "May use ${device.row.name}", lines, ready = device.isOnline && !asking,
        ask = {
            asking = true
            session.act {
                try {
                    device.core.askAccess()
                } finally {
                    asking = false
                }
            }
        },
    ) { line, allow ->
        session.act {
            val who = if (line.device == session.core.deviceId()) "this phone" else "“${line.label}”"
            Trust(activity) { session.lastError = it }.setAccess(who, device.row.name, allow) { device.core.setAccess(line.device, allow) }
        }
    }
}

@Composable
internal fun AccessGroup(title: String, lines: List<AccessLine>, ready: Boolean, ask: () -> Unit, set: (AccessLine, Boolean) -> Unit) = Group(title = title) {
    for (line in lines) key(line.device) {
        SwitchRow(line.label, line.hint, line.allowed, line.canChange) { set(line, it) }
        line.ask?.let { AskForAccess(it, ready, ask) }
    }
}

/** Below this phone's own row: where the user can say yes, why it isn't here, and the button that asks. */
@Composable
private fun AskForAccess(line: AccessAskLine, ready: Boolean, ask: () -> Unit) = Column(
    Modifier.fillMaxWidth().padding(horizontal = ROW_INSET, vertical = T.Space.md), Arrangement.spacedBy(T.Space.sm),
) {
    Text(line.text, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    line.code?.let { Code(it) }
    line.command?.let {
        SelectionContainer { Text(it, color = T.Color.Text.primary(), style = TypeRole.Footnote.style().copy(fontFamily = FontFamily.Monospace)) }
    }
    line.button?.let { AitvarasButton(it, Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = ready, onClick = ask) }
}

/** The code two devices show, to compare. TalkBack reads it character by character. */
@Composable
internal fun Code(code: String) = Text(
    code, Modifier.semantics { contentDescription = "Code ${code.toList().joinToString(" ")}" }, color = T.Color.Text.primary(),
    style = TypeRole.Title2.style(T.FontWeight.semibold).copy(fontFamily = FontFamily.Monospace),
)

/** A device that asks to use another one. The yes is the same switch, with the user's check; the core refuses it once the request ended. */
@Composable
private fun AccessRequestCard(session: Session, request: AccessRequest) {
    val activity = LocalActivity.current as? FragmentActivity
    val inputs = remember(request.device.id, request.row.device, request.askedMs) { CardInputs() }
    val (device, row, askedMs) = request
    val card = remember(row, device.row.name) { accessAskCard(row, "phone", device.row.name) }
    fun answer(allow: Boolean) = session.act {
        try {
            Trust(activity ?: return@act) { session.lastError = it }.setAccess("“${row.name}”", device.row.name, allow) { device.core.answerAccess(row.device, allow, askedMs) }
        } finally {
            inputs.sent = false
        }
    }
    AccessAskCardView(card, inputs, ready = activity != null, answer = ::answer)
}

@Composable
internal fun AccessAskCardView(card: AccessAskCard, inputs: CardInputs, ready: Boolean, answer: (Boolean) -> Unit) = AskCard(
    R.drawable.sym_devices, card.title, card.subtitle, CardTone.NeedsYou,
    listOf(
        CardButton("Don't Allow", ButtonKind.Secondary) { answer(false) },
        CardButton("Allow…", ButtonKind.Primary) { answer(true) },
    ),
    inputs, ready = ready,
) {
    Column {
        Code(card.code)
        Text(card.note, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    }
}

/** A device that asks to join. Letting it in needs the user's check each time; the core refuses it if the device changed since. */
@Composable
fun JoinCard(session: Session, device: WaitingDevice) {
    val activity = LocalActivity.current as? FragmentActivity
    val inputs = remember(device.id) { CardInputs() }
    val name = if (device.name.isEmpty()) "a device without a name" else "“${device.name}”"
    val kind = if (device.hasScreen) "A device with a screen" else "A server"
    val title = if (device.canApprove) "Let $name join your devices?" else "${name.replaceFirstChar { it.uppercase() }} waits for your OK"
    val note = when {
        device.canApprove -> "Only if you just added it, and it shows this code."
        device.approveOn.isEmpty() -> "Say yes on another of your devices with a screen. It shows the same code there."
        else -> "Say yes on ${device.approveOn.joinToString(" or ")}. It shows the same code there."
    }
    AskCard(
        if (device.hasScreen) R.drawable.sym_devices else R.drawable.sym_dns, title,
        if (device.introducedBy.isEmpty()) kind else "$kind, paired on ${device.introducedBy}",
        if (device.canApprove) CardTone.NeedsYou else CardTone.Quiet,
        buildList {
            add(CardButton(if (device.canApprove) "Don't Allow" else "Remove", ButtonKind.Secondary) { session.act { session.core.unpair(device.id) } })
            if (device.canApprove) add(CardButton("Allow…", ButtonKind.Primary) {
                session.act {
                    try {
                        Trust(activity ?: return@act) { session.lastError = it }.letIn(name) { session.core.approveDevice(device.id, device.hasScreen) }
                    } finally {
                        inputs.sent = false
                    }
                }
            })
        },
        inputs, ready = activity != null,
    ) {
        Column {
            Code(device.code)
            Text(note, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
}
