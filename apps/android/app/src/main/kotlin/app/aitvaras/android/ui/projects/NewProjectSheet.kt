package app.aitvaras.android.ui.projects

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.ProjectDraft
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SheetGroupTitle
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.rememberField
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.tokens.AitvarasTokens as T

/** What the sheet shows instead of the form, until something is chosen. */
private sealed interface Step {
    data class Folder(val device: String) : Step
    data class Files(val choice: FilesChoice) : Step
}

/** A name, folders, and how the files get around (android.md, "Projects"); the rest is on the project's page later. */
@Composable
fun NewProjectSheet(session: Session, draft: ProjectDraft) {
    val close = session.projectActions::closeNew
    var step by remember { mutableStateOf<Step?>(null) }
    val back = { step = null }
    val devices = session.devices.filter { it.takesChats }
    val open = step
    val device = (open as? Step.Folder)?.let { folder -> devices.firstOrNull { it.id == folder.device } }
    // A device that went away closes its list, which doesn't open again by itself.
    LaunchedEffect(open, device) { if (open is Step.Folder && device == null) step = null }
    val title = when {
        device != null -> "Folder on ${device.row.name}"
        open is Step.Files -> open.choice.title
        else -> "New project"
    }
    Sheet("New project", close, title = title) {
        when {
            device != null -> {
                var git = false
                FolderBrowser(device, draft.folders[device.id], { git = it }) {
                    draft.setFolder(device.id, it, git)
                    back()
                }
                if (device.id in draft.folders) StepButton("Leave Out") {
                    draft.leaveOut(device.id)
                    back()
                }
                StepButton("Back", ButtonKind.Plain, back)
            }
            open is Step.Files -> {
                FilesOptions(
                    session, open.choice, FilesValues(draft.files, draft.runsOn, draft.mirrors), session.devices.filter { it.id in draft.folders },
                    setStorage = {
                        draft.storage = it
                        back()
                    },
                    setRunsOn = {
                        draft.runsOn = it
                        back()
                    },
                    setMirrors = { draft.mirrors = it },
                )
                StepButton("Back", ButtonKind.Plain, back)
            }
            else -> Form(session, draft, devices) { step = it }
        }
    }
}

@Composable
private fun StepButton(text: String, kind: ButtonKind = ButtonKind.Secondary, press: () -> Unit) =
    AitvarasButton(text, Modifier.fillMaxWidth().padding(top = T.Space.sm), kind, onClick = press)

@Composable
private fun Form(session: Session, draft: ProjectDraft, devices: List<PairedDevice>, open: (Step) -> Unit) {
    var name by rememberField(draft.name)
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (draft.name.isEmpty()) focus.requestFocus() }
    WellField(name, "Name", Modifier.focusRequester(focus)) {
        name = if (it.text.length <= 200) it else name
        draft.name = name.text
    }
    if (devices.isEmpty()) {
        AskText("No device can take chats right now. A project needs a folder on one of them.", Modifier.padding(start = 10.dp, end = 10.dp, top = T.Space.md))
    } else {
        SheetGroupTitle("Folders")
        Group {
            // One that went away since it got a folder stays, so it can be left out.
            for (device in session.devices.filter { !it.takesChats && it.id in draft.folders }) {
                ListRow(device.row.name, device.reachText, symbol = device.row.symbol, online = device.isOnline) { LineButton("Leave Out") { draft.leaveOut(device.id) } }
            }
            for (device in devices) {
                val hint = if (device.id in draft.folders) draft.folders[device.id] ?: "~/Aitvaras/Projects/${draft.name.trim()}" else "Not on this device"
                ListRow(device.row.name, hint, symbol = device.row.symbol, online = device.isOnline, onClick = { open(Step.Folder(device.id)) }) { Next() }
            }
        }
        FilesGroup(session, FilesValues(draft.files, draft.runsOn, draft.mirrors)) { open(Step.Files(it)) }
        val servers = session.servers.rows
        if (servers.isNotEmpty()) Group(title = "MCP servers") {
            for (server in servers) key(server.id) {
                SwitchRow(server.name, "", draft.servers[server.id] ?: server.allProjects, symbol = R.drawable.sym_extension) { draft.servers += server.id to it }
            }
        }
    }
    AitvarasButton(
        if (draft.creating) "Creating…" else "Create", Modifier.fillMaxWidth().padding(top = 14.dp), ButtonKind.Primary,
        enabled = draft.name.isNotBlank() && devices.any { it.id in draft.folders } && !draft.creating,
    ) { session.projectActions.create(draft) }
}
