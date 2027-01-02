package app.aitvaras.android.ui.settings

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.lifecycle.compose.LifecycleResumeEffect
import app.aitvaras.android.R
import app.aitvaras.android.session.PackageQuestion
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.PlacedFile
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SettingValues
import app.aitvaras.android.session.goesOut
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import java.text.DateFormat
import java.util.Date
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.FileState
import uniffi.aitvaras_viewmodels.SettingRow

internal const val RECEIVE_FILES = "device.files.receive"
private const val SHOWN = 5

/** The group Files on a device's page (devices-and-sign-in.md, "Files between devices"); without a [device], this phone's. The words are the core's. */
@Composable
internal fun FilesGroup(session: Session, device: PairedDevice?, receive: SettingRow?, marked: Boolean = false, change: (String) -> Unit) {
    val actions = session.fileActions
    val files = PlacedFile.on(device?.id, session.ownFiles.rows, device?.files?.rows.orEmpty())
    val online = device?.isOnline ?: true
    var all by rememberSaveable { mutableStateOf(false) }
    var menu by remember { mutableStateOf<PlacedFile?>(null) }
    var deleting by remember { mutableStateOf<PlacedFile?>(null) }
    var to by remember { mutableStateOf<PairedDevice?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri -> to?.let { if (uri != null) actions.send(uri, it) } }
    if (receive == null && device == null && files.isEmpty()) return
    Group(title = "Files") {
        receive?.let { row -> Marked(marked) { SwitchRow(row.name, row.hint, SettingValues.bool(row.valueJson) ?: true, online) { change(it.toString()) } } }
        device?.let {
            ListRow(actions.said(it) ?: "Send a file to ${it.row.name}") {
                LineButton("Send File…") {
                    to = it
                    if (!actions.sending) pick.launch(arrayOf("*/*"))
                }
            }
        }
        for (file in if (all) files else files.take(SHOWN)) key(file.here, file.row.device, file.row.id) {
            FileLine(file, { if (file.here && !file.row.goesOut) actions.open(file.row) else menu = file }, { menu = file }) { actions.retry(file, device) }
        }
        if (files.size > SHOWN && !all) ListRow("Show all ${files.size}", onClick = { all = true }) { Next() }
    }
    menu?.let { file ->
        FileMenu(session, file, { menu = null }) {
            menu = null
            deleting = file
        }
    }
    deleting?.let { file ->
        Ask(
            "Delete “${file.row.name}”?", { deleting = null },
            confirm = {
                AitvarasButton("Delete", kind = ButtonKind.DestructiveConfirm) {
                    deleting = null
                    actions.delete(file, device)
                }
            },
        ) { AskText(if (file.row.goesOut) "It isn't sent then." else "It is deleted for good.") }
    }
}

@Composable
internal fun FileLine(file: PlacedFile, open: () -> Unit, menu: () -> Unit, retry: () -> Unit) {
    val row = file.row
    val stuck = row.state == FileState.STUCK
    ListRow(
        row.name, symbol = R.drawable.sym_description, onClick = open, onLongClick = menu,
        below = {
            Text("${row.line} · ${time(row.atMs)}", color = if (stuck) T.Color.State.needsYou() else T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            row.note?.let { Text("“$it”", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
        },
    ) {
        if (stuck) LineButton("Try Again", onClick = retry)
        else if (row.state == FileState.NEW) Box(Modifier.size(T.Space.sm).background(T.Color.State.running(), CircleShape).semantics { contentDescription = "Not opened yet" })
    }
}

private fun time(ms: ULong): String {
    val at = Date(ms.toLong())
    val day = DateFormat.getDateInstance(DateFormat.MEDIUM)
    return if (day.format(at) == day.format(Date())) DateFormat.getTimeInstance(DateFormat.SHORT).format(at) else DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(at)
}

@Composable
private fun FileMenu(session: Session, file: PlacedFile, close: () -> Unit, delete: () -> Unit) = Sheet(file.row.name, close) {
    val actions = session.fileActions
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument(session.files.type(file.row.name))) { uri ->
        if (uri != null) actions.save(file.row, uri)
        close()
    }
    if (file.here && !file.row.goesOut) {
        MenuRow("Open", R.drawable.sym_visibility) {
            close()
            actions.open(file.row)
        }
        MenuRow("Save…", R.drawable.sym_arrow_downward) { save.launch(file.row.name) }
        MenuRow("Share…", R.drawable.sym_arrow_forward) {
            close()
            actions.share(file.row)
        }
    }
    MenuRow("Delete…", R.drawable.sym_delete, danger = true, onClick = delete)
}

/** Which of the user's devices gets a file. One that is away gets it later. */
@Composable
internal fun SendToDevice(session: Session, close: () -> Unit, pick: (PairedDevice) -> Unit) = Sheet("Send to Device", close) {
    if (session.devices.isEmpty()) AskText("Add a device first, in Settings.")
    for (device in session.devices) MenuRow(device.row.name, device.row.symbol, hint = if (device.row.link == DeviceLink.ONLINE) null else "Away, gets it later") {
        close()
        pick(device)
    }
}

/** An app package the user opened, before Android's own question (devices-and-sign-in.md, "An app package on the phone"). */
@Composable
fun InstallQuestion(session: Session) {
    val question = session.fileActions.question ?: return
    var allowed by remember(question) { mutableStateOf(session.files.mayInstall) }
    LifecycleResumeEffect(question) {
        allowed = session.files.mayInstall
        onPauseOrDispose {}
    }
    InstallDialog(question, allowed, session.fileActions::dismiss, session.files::askToInstall, session.fileActions::install)
}

@Composable
internal fun InstallDialog(question: PackageQuestion, allowed: Boolean, close: () -> Unit, allow: () -> Unit, install: () -> Unit) {
    val app = question.app
    if (app == null) return Ask(question.name, close, dismiss = null, confirm = { AitvarasButton("Close", kind = ButtonKind.Plain, onClick = close) }) {
        AskText("This file isn't an app that Android can read.")
    }
    Ask(
        "Install “${app.label}”?", close,
        confirm = {
            if (allowed) AitvarasButton("Install…", kind = ButtonKind.Primary, onClick = install)
            else AitvarasButton("Open Settings", kind = ButtonKind.Primary, onClick = allow)
        },
    ) {
        AskText(if (app.version.isEmpty()) "${app.id}." else "Version ${app.version}, ${app.id}.")
        AskText("${question.from}.")
        AskText("Aitvaras hasn't checked what this app does. Android asks you once more.")
        if (!allowed) AskText("Android first asks whether Aitvaras may install apps.")
    }
}
