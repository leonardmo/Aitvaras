package app.aitvaras.android.ui.settings

import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.fragment.app.FragmentActivity
import app.aitvaras.android.BuildConfig
import app.aitvaras.android.R
import app.aitvaras.android.device.UserCheckResult
import app.aitvaras.android.device.confirmUser
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SettingValues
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
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.AskCard
import app.aitvaras.android.ui.chat.CardButton
import app.aitvaras.android.ui.chat.CardTone
import app.aitvaras.android.ui.chat.LineButton
import app.aitvaras.android.ui.pairing.AddDevicePage
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.AccessRow
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.WaitingDevice

/**
 * Settings: a list of pages, then the page (settings-and-empty-states.md).
 * Every setting comes from the core's registry; the phone leaves out what
 * only a Mac or a server does.
 */
@Composable
fun SettingsScreen(session: Session) {
    val leave = { session.settingsPage = null }
    BackHandler(session.settingsPage != null, leave)
    when (val open = session.settingsPage) {
        null -> Pages(session) { session.settingsPage = it }
        CHATS -> RegistryPage(session, "Chats", SettingsPage.CHATS, leave)
        PERMISSIONS -> Permissions(session, leave)
        PHONE -> RegistryPage(session, "This phone", SettingsPage.DEVICE, leave)
        APPEARANCE -> RegistryPage(session, "Appearance", SettingsPage.APPEARANCE, leave)
        ADD_DEVICE -> AddDevicePage(session, leave)
        else -> DevicePage(session, session.devices.firstOrNull { it.id == open }, leave)
    }
}

private const val CHATS = "chats"
private const val PERMISSIONS = "permissions"
private const val PHONE = "phone"
private const val APPEARANCE = "appearance"
private const val ADD_DEVICE = "add-device"

@Composable
private fun Pages(session: Session, open: (String) -> Unit) = LazyColumn(Modifier.fillMaxSize()) {
    item { ScreenTitle("Settings") }
    items(session.group.waiting, key = { "waiting ${it.id}" }) {
        Box(Modifier.padding(horizontal = T.Space.lg, vertical = T.Space.sm)) { JoinCard(session, it) }
    }
    item { GroupTitle("All devices") }
    item { ListRow("Chats", symbol = R.drawable.sym_chat, onClick = { open(CHATS) }) { Opens() } }
    item { ListRow("Permissions", symbol = R.drawable.sym_verified, onClick = { open(PERMISSIONS) }) { Opens() } }
    item { GroupTitle("Devices") }
    item { ListRow("This phone", symbol = R.drawable.sym_mobile, onClick = { open(PHONE) }) { Opens() } }
    items(session.devices, key = { it.id }) { device ->
        val symbol = if (device.row.hasScreen == false) R.drawable.sym_dns else R.drawable.sym_laptop_mac
        ListRow(device.row.name, device.row.status, symbol = symbol, onClick = { open(device.id) }) { Opens() }
    }
    item { ListRow("Add device", symbol = R.drawable.sym_add, onClick = { open(ADD_DEVICE) }) { Opens() } }
    item { GroupTitle("This phone") }
    item { ListRow("Appearance", symbol = R.drawable.sym_brush, onClick = { open(APPEARANCE) }) { Opens() } }
    item { ListRow("Version", BuildConfig.VERSION_NAME, symbol = R.drawable.sym_info) }
}

@Composable
private fun Opens() = Symbol(R.drawable.sym_chevron_right, tint = T.Color.Text.tertiary())

/** How it's reached. A device this phone can't reach itself still syncs, through the server. */
val DeviceRow.status: String
    get() = when (link) {
        DeviceLink.ONLINE -> "Online"
        DeviceLink.OFFLINE -> syncsThrough?.let { "Syncs through $it" } ?: "Offline"
        DeviceLink.CONNECTING -> "Connecting…"
        DeviceLink.UPDATE_NEEDED -> "Needs an update"
    }

/** What does something on a phone. The updater, the Mac's backdrop and its shortcuts don't. */
fun SettingRow.isForPhone() = id !in setOf(
    "device.updates.check", "device.updates.automatic", "device.updates.keepVersion", "device.notifications.sound",
    "appearance.backdrop", "appearance.backdropColors", "appearance.alwaysAnimate", "appearance.chatTextSize",
) && when (control) {
    is SettingControl.Toggle, is SettingControl.Choice, is SettingControl.Text -> true
    is SettingControl.ColorPair, is SettingControl.Addresses, is SettingControl.Port, is SettingControl.Action -> false
}

@Composable
private fun RegistryPage(session: Session, title: String, page: SettingsPage, back: () -> Unit) {
    val rows = session.settings.rows.filter { it.page == page && it.isForPhone() }
    LazyColumn(Modifier.fillMaxSize()) {
        item(key = "title") { ScreenTitle(title, back = back) }
        if (rows.isEmpty()) item(key = "empty") { EmptyState("Nothing to set here yet") }
        registry(rows) { row, json -> session.set(row, json) }
    }
}

private fun LazyListScope.registry(rows: List<SettingRow>, enabled: Boolean = true, change: (SettingRow, String) -> Unit) {
    for ((group, inside) in rows.groupBy { it.group }) {
        item(key = "group $group") { GroupTitle(group) }
        items(inside, key = { it.id }) { SettingControlRow(it, enabled) { json -> change(it, json) } }
    }
}

@Composable
private fun SettingControlRow(row: SettingRow, enabled: Boolean, change: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    when (val control = row.control) {
        is SettingControl.Toggle -> SwitchRow(row.name, row.hint, SettingValues.bool(row.valueJson) ?: false, enabled) { change(it.toString()) }
        is SettingControl.Choice -> {
            val value = SettingValues.string(row.valueJson).orEmpty()
            ListRow(row.name, row.hint, onClick = if (enabled) ({ open = true }) else null) { Value(SettingValues.title(value)) }
            if (open) Sheet(row.name, { open = false }) {
                OptionList(control.choices.map { Option(it, SettingValues.title(it)) }, value) {
                    open = false
                    if (it != value) change(SettingValues.quoted(it))
                }
            }
        }
        is SettingControl.Text -> {
            val value = SettingValues.string(row.valueJson).orEmpty()
            ListRow(row.name, row.hint, onClick = if (enabled) ({ open = true }) else null) { Value(value.ifEmpty { "Default" }) }
            if (open) TextDialog(row, value, control.maxLength.toInt(), { open = false }) { change(SettingValues.quoted(it)) }
        }
        else -> {}
    }
}

@Composable
private fun Value(text: String) = Text(text, color = T.Color.Text.secondary(), style = TypeRole.Body.style())

@Composable
private fun TextDialog(row: SettingRow, value: String, limit: Int, close: () -> Unit, change: (String) -> Unit) {
    var text by remember { mutableStateOf(value) }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(row.name, style = TypeRole.Title3.style(T.FontWeight.semibold)) },
        text = { OutlinedTextField(text, { text = it.take(limit) }, Modifier.fillMaxWidth(), singleLine = true, placeholder = { Text("Agent's default") }) },
        confirmButton = {
            AitvarasButton("Save", kind = ButtonKind.Primary) {
                close()
                if (text.trim() != value) change(text.trim())
            }
        },
        dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain, onClick = close) },
    )
}

@Composable
private fun Permissions(session: Session, back: () -> Unit) = LazyColumn(Modifier.fillMaxSize()) {
    item(key = "title") { ScreenTitle("Permissions", back = back) }
    val grants = session.grants.rows
    if (grants.isEmpty()) item(key = "empty") { EmptyState("Nothing yet", "Always Allow on a card adds it here.") }
    for ((project, inside) in grants.groupBy { it.projectId }) {
        item(key = "project $project") { GroupTitle(inside.first().projectName) }
        items(inside, key = { it.id }) { grant ->
            ListRow(grant.tool, "Always allowed") { LineButton("Remove") { session.act { session.core.removeGrant(grant.id) } } }
        }
    }
}

@Composable
private fun DevicePage(session: Session, device: PairedDevice?, back: () -> Unit) {
    var unpairing by remember { mutableStateOf(false) }
    LazyColumn(Modifier.fillMaxSize()) {
        item(key = "title") { ScreenTitle(device?.row?.name ?: "Device", back = back) }
        if (device == null) {
            item { EmptyState("This device is no longer paired.") }
            return@LazyColumn
        }
        val online = device.isOnline
        item { ListRow("Connection", device.row.status) }
        device.row.appVersion?.let { item { ListRow("Version", it) } }
        val access = device.details?.access.orEmpty()
        if (online && access.isNotEmpty()) {
            item { GroupTitle("May use this device") }
            items(access, key = { "access ${it.device}" }) { AccessSwitch(session, device, it) }
        }
        // Appearance belongs to the screen in front of the user.
        val rows = device.settings.rows.filter {
            it.page != SettingsPage.APPEARANCE && (it.control is SettingControl.Toggle || it.control is SettingControl.Choice || it.control is SettingControl.Text)
        }
        registry(rows, online) { row, json -> session.act { device.core.setSetting(row.id, json) } }
        item {
            Box(Modifier.padding(T.Space.lg)) { AitvarasButton("Unpair…", Modifier.fillMaxWidth(), ButtonKind.Destructive) { unpairing = true } }
        }
    }
    if (unpairing && device != null) {
        AlertDialog(
            onDismissRequest = { unpairing = false },
            title = { Text("Unpair ${device.row.name}?", style = TypeRole.Title3.style(T.FontWeight.semibold)) },
            text = { Text("It can't reach this phone or your chats until you pair it again.", style = TypeRole.Body.style()) },
            confirmButton = {
                AitvarasButton("Unpair", kind = ButtonKind.DestructiveConfirm) {
                    unpairing = false
                    back()
                    session.act { session.core.unpair(device.id) }
                }
            },
            dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain) { unpairing = false } },
        )
    }
}

/** Always or Never (D35). Turning it on needs the user's check; the used device decides. */
@Composable
private fun AccessSwitch(session: Session, device: PairedDevice, row: AccessRow) {
    val activity = LocalActivity.current as? FragmentActivity ?: return
    val mine = row.device == session.core.deviceId()
    val hint = when {
        row.allowed -> "Runs chats, changes settings and answers questions there."
        row.canAllow -> "Syncs, and reads copies of chats."
        else -> "Allow it on ${device.row.name} or on another device with a screen."
    }
    SwitchRow(if (mine) "This phone" else row.name, hint, row.allowed, row.allowed || row.canAllow) { allow ->
        session.act {
            val who = if (mine) "this phone" else "“${row.name}”"
            val check = if (allow) activity.confirmUser("Let $who use “${device.row.name}”") else UserCheckResult.Confirmed
            when (check) {
                UserCheckResult.Confirmed -> device.core.setAccess(row.device, allow)
                UserCheckResult.Cancelled -> {}
                is UserCheckResult.Failed -> session.lastError = check.why
            }
        }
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
                        when (val check = activity!!.confirmUser("Let $name join your devices")) {
                            UserCheckResult.Confirmed -> session.core.approveDevice(device.id, device.hasScreen)
                            UserCheckResult.Cancelled -> {}
                            is UserCheckResult.Failed -> session.lastError = check.why
                        }
                    } finally {
                        inputs.sent = false
                    }
                }
            })
        },
        inputs, ready = activity != null,
    ) {
        Column {
            Text(device.code, color = T.Color.Text.primary(), style = TypeRole.Title2.style(T.FontWeight.semibold))
            Text(note, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
}
