package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.SHEET_TEXT
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.GroupNote
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ModelServerRow
import uniffi.aitvaras_viewmodels.ModelServerTrust

private const val WORKS = "Ollama, LM Studio, llama.cpp or another server with an OpenAI-compatible address."

/** The servers whose models a device's chats can use (devices-and-sign-in.md, "Model servers"). */
@Composable
fun ModelServers(session: Session, device: PairedDevice) {
    if (!LocalModels.runOn(device)) return
    var chosen by remember { mutableStateOf<ModelServerRow?>(null) }
    var removing by remember { mutableStateOf<ModelServerRow?>(null) }
    var confirming by remember { mutableStateOf<ModelServerRow?>(null) }
    var adding by remember { mutableStateOf(false) }
    ModelServerRows(device.details?.modelServers.orEmpty(), { chosen = it }) { adding = true }
    chosen?.let { server ->
        ModelServerSheet(
            server, { chosen = null },
            confirm = {
                chosen = null
                confirming = server
            },
            unconfirm = {
                chosen = null
                session.act { device.core.unconfirmModelServer(server.id) }
            },
            remove = {
                chosen = null
                removing = server
            },
        )
    }
    removing?.let { server ->
        Ask(
            "Remove ${server.name}?", { removing = null },
            confirm = {
                AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                    removing = null
                    session.act { device.core.removeModelServer(server.id) }
                }
            },
        ) { AskText("Chats on its models stay, and need another model to go on.") }
    }
    confirming?.let { server ->
        Ask(
            "Does “${server.name}” run on your own machine?", { confirming = null },
            confirm = {
                AitvarasButton("Yes, It's Mine", kind = ButtonKind.Primary) {
                    confirming = null
                    // What its row showed, so that it holds only for that server.
                    server.confirmable?.let { shown -> session.act { device.core.confirmModelServer(server.id, shown) } }
                }
            },
        ) { AskText("Its models then count as local, so they can get sensitive memories. Say no if it passes requests on to a service.") }
    }
    if (adding) AddModelServer(session, device) { adding = false }
}

@Composable
internal fun ModelServerRows(servers: List<ModelServerRow>, open: (ModelServerRow) -> Unit, add: () -> Unit) = Group(title = "Model servers") {
    for (server in servers) ListRow(server.name, LocalModels.hint(server), symbol = R.drawable.sym_memory, onClick = { open(server) }) { Next() }
    ListRow("Add server", if (servers.isEmpty()) WORKS else "", symbol = R.drawable.sym_add, onClick = add) { Next() }
}

/** What the Mac has in the row's button and menu. */
@Composable
private fun ModelServerSheet(server: ModelServerRow, close: () -> Unit, confirm: () -> Unit, unconfirm: () -> Unit, remove: () -> Unit) = Sheet(server.name, close) {
    AskText(LocalModels.hint(server), Modifier.padding(start = SHEET_TEXT, end = SHEET_TEXT, bottom = T.Space.sm))
    if (server.confirmable != null) MenuRow("My own machine…", R.drawable.sym_verified, onClick = confirm)
    if (server.trust == ModelServerTrust.CONFIRMED || server.trust == ModelServerTrust.CONFIRMED_ELSEWHERE) {
        MenuRow("No longer my own machine", R.drawable.sym_cloud, onClick = unconfirm)
    }
    MenuRow("Remove…", R.drawable.sym_delete, danger = true, onClick = remove)
}

@Composable
private fun AddModelServer(session: Session, device: PairedDevice, close: () -> Unit) {
    var address by rememberField("")
    var name by rememberField("")
    var problem by remember { mutableStateOf<String?>(null) }
    var adding by remember { mutableStateOf(false) }
    Sheet("Add a model server for ${device.row.name}", close) {
        Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
            WellField(address, "Address, such as http://127.0.0.1:1234", keyboard = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Uri)) { address = it }
            WellField(name, "Name (optional)") { name = it }
            GroupNote(problem ?: "$WORKS ${device.row.name} has to reach it.")
            AitvarasButton("Add", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = !adding && address.text.isNotBlank()) {
                adding = true
                session.act {
                    try {
                        device.core.addModelServer(name.text.trim(), address.text.trim())
                        close()
                    } catch (error: uniffi.aitvaras_viewmodels.CoreException) {
                        // What is wrong with an address shows here, next to it.
                        problem = error.words()
                    } finally {
                        adding = false
                    }
                }
            }
        }
    }
}
