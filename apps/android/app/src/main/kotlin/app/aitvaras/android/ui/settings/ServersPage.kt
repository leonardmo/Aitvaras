package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.ScreenTitle
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.LineButton
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.McpServerKind
import uniffi.aitvaras_viewmodels.McpServerRow

/** All devices > MCP servers (mcp-servers.md): each server, where it's on, and Remove. */
@Composable
fun ServersPage(session: Session, back: () -> Unit) {
    var removing by remember { mutableStateOf<McpServerRow?>(null) }
    LazyColumn(Modifier.fillMaxSize()) {
        item(key = "title") { ScreenTitle("MCP servers", back = back) }
        if (session.servers.rows.isEmpty()) item(key = "empty") { EmptyState("No servers yet", "Ask an agent to set one up; you approve it on a card.") }
        for (server in session.servers.rows) {
            item(key = "server ${server.id}") {
                GroupTitle(server.name)
                ListRow(server.target, kind(server)) { LineButton("Remove…") { removing = server } }
            }
            items(server.projects, key = { "server ${server.id} ${it.projectId}" }) { project ->
                SwitchRow(project.projectName, "", project.on) { session.act { session.core.setMcpServerOn(server.id, project.projectId, it) } }
            }
        }
    }
    removing?.let { server ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text("Remove ${server.name}?", style = TypeRole.Title3.style(T.FontWeight.semibold)) },
            text = { Text("Agents can no longer use it on any of your devices.", style = TypeRole.Body.style()) },
            confirmButton = {
                AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                    removing = null
                    session.act { session.core.deleteMcpServer(server.id) }
                }
            },
            dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain) { removing = null } },
        )
    }
}

private fun kind(server: McpServerRow) = listOfNotNull(
    if (server.kind == McpServerKind.HTTP) "URL" else "Command",
    "not encrypted".takeIf { server.unencrypted },
    "one device only".takeIf { server.runsLocallyOnly },
    server.secretSettings.takeIf { it.isNotEmpty() }?.let { "secrets: ${it.joinToString(", ")}" },
).joinToString(", ")
