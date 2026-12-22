package app.aitvaras.android.ui.settings

import app.aitvaras.android.ui.LineButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.approve
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.SubPage
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import uniffi.aitvaras_viewmodels.McpServerKind
import uniffi.aitvaras_viewmodels.McpServerRow

/** All devices > MCP servers (mcp-servers.md): each server, where it's on, and Remove. */
@Composable
fun ServersPage(session: Session, back: () -> Unit) {
    var removing by remember { mutableStateOf<McpServerRow?>(null) }
    SubPage("MCP servers", back) {
        if (session.servers.rows.isEmpty()) item(key = "empty") { EmptyState("No servers yet", "Ask an agent to set one up; you approve it on a card.") }
        for (server in session.servers.rows) item(key = "server ${server.id}") {
            Group(title = server.name) {
                ListRow(server.target, kind(server), symbol = R.drawable.sym_extension) { LineButton("Remove…") { removing = server } }
                for (project in server.projects) key(project.projectId) {
                    SwitchRow(project.projectName, "", project.on) { session.act { session.core.setMcpServerOn(server.id, project.projectId, it) } }
                }
            }
        }
    }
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

private fun kind(server: McpServerRow) = listOfNotNull(
    if (server.kind == McpServerKind.HTTP) "URL" else "Command",
    "not encrypted".takeIf { server.unencrypted },
    "one device only".takeIf { server.runsLocallyOnly },
    server.secretSettings.takeIf { it.isNotEmpty() }?.let { "secrets: ${it.joinToString(", ")}" },
).joinToString(", ")
