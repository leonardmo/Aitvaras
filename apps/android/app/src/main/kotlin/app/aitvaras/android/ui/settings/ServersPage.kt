package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.approve
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.GroupNote
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SubPage
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.chat.QuietLine
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.CancellationException
import uniffi.aitvaras_viewmodels.McpServerKind
import uniffi.aitvaras_viewmodels.McpServerRow

/** All devices > MCP servers (mcp-servers.md): each server, where it's on, and Remove. */
@Composable
fun ServersPage(session: Session, back: () -> Unit) {
    var removing by remember { mutableStateOf<McpServerRow?>(null) }
    var adding by remember { mutableStateOf(false) }
    SubPage("MCP servers", back) {
        if (session.servers.rows.isEmpty()) item(key = "empty") { EmptyState("No servers yet", "Add one by its web address, or ask an agent to set one up.") }
        for (server in session.servers.rows) item(key = "server ${server.id}") {
            Group(title = server.name) {
                ListRow(server.target, kind(server), symbol = R.drawable.sym_extension) { LineButton("Remove…") { removing = server } }
                for (project in server.projects) key(project.projectId) {
                    SwitchRow(project.projectName, "", project.on) { session.act { session.core.setMcpServerOn(server.id, project.projectId, it) } }
                }
            }
        }
        item(key = "add") { Group { ListRow("Add server…", symbol = R.drawable.sym_add, onClick = { adding = true }) } }
        // A phone runs no chats, so it connects to no server itself.
        if (session.servers.rows.any { it.kind == McpServerKind.HTTP }) item(key = "note") {
            GroupNote("Each device that runs chats connects to a server by itself. If one wants a sign-in or a key, open Settings, MCP servers on that device.")
        }
    }
    if (adding) Sheet("Add a server", { adding = false }) { AddServer(session) { adding = false } }
    removing?.let { server ->
        Ask(
            "Remove ${server.name}?", { removing = null },
            confirm = {
                AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                    removing = null
                    session.act { session.core.deleteMcpServer(server.id) }
                }
            },
        ) { AskText("Agents can no longer use it on any of your devices.") }
    }
}

/** A hosted one: its name, address and where it may be used. */
@Composable
internal fun AddServer(session: Session, close: () -> Unit) {
    var name by remember { mutableStateOf(TextFieldValue()) }
    var address by remember { mutableStateOf(TextFieldValue()) }
    var project by rememberSaveable { mutableStateOf<String?>(null) }
    var choosing by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    val places = listOf(Option<String?>(null, "All projects")) + session.projects.rows.map { Option<String?>(it.id, it.name) }
    // The chosen project may be deleted meanwhile, on any device.
    val place = places.firstOrNull { it.value == project }
    fun add() {
        busy = true
        problem = null
        session.act {
            try {
                session.addServer(name.text.trim(), address.text.trim(), project)
                close()
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                problem = error.words()
            } finally {
                busy = false
            }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
        if (choosing) {
            OptionList(places, project) {
                project = it
                choosing = false
            }
            return@Column
        }
        AskText("A hosted one, by its web address. To run one as a command, ask an agent.")
        WellField(name, "Name") { name = it }
        WellField(address, "Address, such as https://mcp.example.com/mcp", keyboard = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Uri)) { address = it }
        Group { ListRow("Use in", onClick = { choosing = true }) { Next(place?.title ?: "Choose a project") } }
        problem?.let { QuietLine(R.drawable.sym_error, it, wraps = true, tint = T.Color.State.failed()) }
        AitvarasButton(
            if (busy) "Adding…" else "Add Server", Modifier.fillMaxWidth(), ButtonKind.Primary,
            enabled = !busy && place != null && name.text.isNotBlank() && address.text.isNotBlank(), onClick = ::add,
        )
    }
}

private fun kind(server: McpServerRow) = listOfNotNull(
    if (server.kind == McpServerKind.HTTP) "URL" else "Command",
    "not encrypted".takeIf { server.unencrypted },
    "one device only".takeIf { server.runsLocallyOnly },
    server.secretSettings.takeIf { it.isNotEmpty() }?.let { "secrets: ${it.joinToString(", ")}" },
).joinToString(", ")
