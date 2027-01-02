package app.aitvaras.android.ui.settings

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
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
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.ui.chat.SecretField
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
import java.net.URI
import kotlinx.coroutines.CancellationException
import uniffi.aitvaras_viewmodels.McpServerKind
import uniffi.aitvaras_viewmodels.McpServerRow
import uniffi.aitvaras_viewmodels.McpToolRow
import uniffi.aitvaras_viewmodels.ToolMarkKind

/** All devices > MCP servers (mcp-servers.md): the list, and one server's page. */
@Composable
fun ServersPage(session: Session, back: () -> Unit) {
    var opened by rememberSaveable { mutableStateOf<String?>(null) }
    var adding by remember { mutableStateOf(false) }
    session.servers.rows.firstOrNull { it.id == opened }?.let { server ->
        BackHandler { opened = null }
        key(server.id) { ServerPage(session, server) { opened = it } }
        return
    }
    SubPage("MCP servers", back) {
        if (session.servers.rows.isEmpty()) item(key = "empty") { EmptyState("No servers yet", "Add one by its web address, or ask an agent to set one up.") }
        else item(key = "servers") {
            Group {
                for (server in session.servers.rows) key(server.id) {
                    ListRow(server.name, "${server.target}\n${ServerWords.places(server)}", symbol = R.drawable.sym_extension, onClick = { opened = server.id }) { Next() }
                }
            }
        }
        item(key = "add") { Group { ListRow("Add server…", symbol = R.drawable.sym_add, onClick = { adding = true }) } }
        // A phone runs no chats, so it connects to no server itself.
        if (session.servers.rows.any { it.kind == McpServerKind.HTTP }) item(key = "note") { GroupNote(ServerWords.ELSEWHERE) }
    }
    if (adding) Sheet("Add a server", { adding = false }) { AddServer(session) { adding = false } }
}

/** One server: its address, its keys by name, where it's on, what its tools count as, and Remove. */
@Composable
internal fun ServerPage(session: Session, server: McpServerRow, open: (String?) -> Unit) {
    var editing by remember { mutableStateOf(false) }
    var replacing by remember { mutableStateOf<String?>(null) }
    var adding by remember { mutableStateOf(false) }
    // This phone keeps no key; the devices that run chats each have their own.
    val devices = session.devices.filter { it.takesChats }
    var marking by remember { mutableStateOf<McpToolRow?>(null) }
    var removing by remember { mutableStateOf(false) }
    var showsAll by rememberSaveable { mutableStateOf(false) }
    val web = server.kind == McpServerKind.HTTP
    SubPage(server.name, { open(null) }) {
        item(key = "server") {
            Group(title = "Server") {
                ListRow(server.target, ServerWords.kind(server), mono = !web, onClick = { editing = true }.takeIf { web }) { if (web) Next("Edit…") }
                for (name in server.secretSettings) {
                    ListRow(name, "Each device keeps its own, and never shows it", symbol = R.drawable.sym_lock, onClick = { replacing = name }.takeIf { devices.isNotEmpty() }) { if (devices.isNotEmpty()) Next("Replace…") }
                }
                if (server.takesFirstKey) ListRow("Key", ServerWords.NO_KEY, symbol = R.drawable.sym_lock, onClick = { adding = true }.takeIf { devices.isNotEmpty() }) { if (devices.isNotEmpty()) Next("Add key…") }
            }
        }
        item(key = "projects") {
            Group(title = "Projects") {
                for (project in server.projects) key(project.projectId) {
                    SwitchRow(project.projectName, "", project.on) { session.act { session.core.setMcpServerOn(server.id, project.projectId, it) } }
                }
            }
        }
        if (server.marks.isNotEmpty()) item(key = "tools") {
            Group(title = "Tools") {
                for (tool in if (showsAll) server.marks else server.marks.take(SHOWN)) key(tool.tool) {
                    ListRow(tool.tool, onClick = { marking = tool }) { Next(ServerWords.mark(tool.mark)) }
                }
                if (server.marks.size > SHOWN) ListRow(if (showsAll) "Show less" else "Show all ${server.marks.size} tools", onClick = { showsAll = !showsAll })
            }
        }
        item(key = "note") { GroupNote(listOfNotNull(ServerWords.MARKS.takeIf { server.marks.isNotEmpty() }, ServerWords.NO_TOOLS.takeIf { server.marks.isEmpty() }, ServerWords.ELSEWHERE.takeIf { web }).joinToString("\n\n")) }
        item(key = "remove") { Box(Modifier.padding(top = T.Space.xl)) { AitvarasButton("Remove Server…", Modifier.fillMaxWidth(), ButtonKind.Destructive) { removing = true } } }
    }
    if (editing) Sheet("Change the address", { editing = false }) { EditAddress(session, server) { editing = false; if (it != null) open(it) } }
    replacing?.let { name -> Sheet("Replace $name", { replacing = null }) { GiveKey(session, server, name, devices) { replacing = null } } }
    if (adding) Sheet("Add a key", { adding = false }) { GiveKey(session, server, null, devices) { adding = false } }
    marking?.let { tool ->
        Sheet(tool.tool, { marking = null }) {
            OptionList(ToolMarkKind.entries.map { Option(it, ServerWords.mark(it), ServerWords.means(it)) }, tool.mark) {
                marking = null
                session.act { session.core.setMcpToolMark(server.id, tool.tool, it, tool.definition) }
            }
        }
    }
    if (removing) Ask(
        "Remove ${server.name}?", { removing = false },
        confirm = {
            AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                removing = false
                session.act { session.core.deleteMcpServer(server.id) }
                open(null)
            }
        },
    ) { AskText("Agents can no longer use it on any of your devices.") }
}

/** [close] gets the server's id: a new one for another host, none after an error. */
@Composable
private fun EditAddress(session: Session, server: McpServerRow, close: (String?) -> Unit) {
    var address by remember { mutableStateOf(TextFieldValue(server.target)) }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    fun save() {
        busy = true
        problem = null
        session.act {
            try {
                close(session.core.setMcpServerAddress(server.id, address.text.trim()))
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
        AskText(ServerWords.addressNote(server.target, address.text.trim()))
        WellField(address, "Address", keyboard = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Uri)) { address = it }
        problem?.let { QuietLine(R.drawable.sym_error, it, wraps = true, tint = T.Color.State.failed()) }
        AitvarasButton(
            if (busy) "Saving…" else "Save", Modifier.fillMaxWidth(), ButtonKind.Primary,
            enabled = !busy && address.text.isNotBlank() && address.text.trim() != server.target, onClick = ::save,
        )
    }
}

/** A web server nobody gave a key yet. Only a device that connects to it knows whether it wants one. */
private val McpServerRow.takesFirstKey get() = kind == McpServerKind.HTTP && secretSettings.isEmpty() && !unencrypted && !onlyHere

/** A new value for the secret [name] of a server, or without one its first key, sent to the one device that is to keep it. */
@Composable
private fun GiveKey(session: Session, server: McpServerRow, name: String?, devices: List<PairedDevice>, close: () -> Unit) {
    var chosen by remember { mutableStateOf(devices.firstOrNull()?.id) }
    var value by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    // Gone while the sheet was open: never to another device instead.
    val device = devices.firstOrNull { it.id == chosen }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
        AskText(if (name == null) ServerWords.FIRST_KEY else "The new value goes to the device you choose, and only there. This phone doesn't keep it.")
        OptionList(devices.map { Option(it.id, it.row.name) }, chosen ?: "") { chosen = it }
        SecretField(if (name == null) "Key" else "New value", value) { value = it }
        problem?.let { QuietLine(R.drawable.sym_error, it, wraps = true, tint = T.Color.State.failed()) }
        AitvarasButton(if (name == null) { if (busy) "Checking…" else "Add" } else if (busy) "Replacing…" else "Replace", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = !busy && device != null && value.isNotBlank()) {
            busy = true
            problem = null
            session.act {
                try {
                    if (name == null) device?.core?.addMcpKey(server.id, value) else device?.core?.replaceMcpSecret(server.id, name, value)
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
    }
}

/** How many tools show before "Show all". */
private const val SHOWN = 8

internal object ServerWords {
    const val MARKS = "Ask runs reads by itself. Auto also runs changes. Critical tools always ask, except in Full access."
    const val NO_TOOLS = "This phone doesn't connect to servers, so it shows a tool once you set what it counts as on a computer."
    const val ELSEWHERE = "Each device that runs chats connects to a server by itself. If one wants a sign-in, open Settings, MCP servers on that device."
    const val NO_KEY = "None yet. Only for a server that asks for one"
    const val FIRST_KEY = "The key goes to the device you choose, and only there. This phone doesn't keep it. That device first checks that the server has no sign-in in the browser."

    fun kind(server: McpServerRow) = listOfNotNull(if (server.kind == McpServerKind.HTTP) "Web address" else "Command", "only on this device".takeIf { server.onlyHere }, "not encrypted".takeIf { server.unencrypted }).joinToString()

    fun places(server: McpServerRow): String {
        val on = server.projects.filter { it.on }
        return when {
            on.isEmpty() -> "Off everywhere"
            on.size == server.projects.size -> "On in all projects"
            on.size == 1 -> "On in ${on[0].projectName}"
            else -> "On in ${on.size} projects"
        }
    }

    fun mark(kind: ToolMarkKind) = when (kind) {
        ToolMarkKind.READ -> "Reads"
        ToolMarkKind.CHANGE -> "Changes"
        ToolMarkKind.CRITICAL -> "Critical"
    }

    fun means(kind: ToolMarkKind) = when (kind) {
        ToolMarkKind.READ -> "Runs without asking"
        ToolMarkKind.CHANGE -> "Asks in Ask, runs in Auto"
        ToolMarkKind.CRITICAL -> "Asks, except in Full access"
    }

    fun addressNote(old: String, new: String) =
        if (moves(old, new)) "This is another host. It doesn't get the key or sign-in of the old one, and what you always allowed asks again."
        else "On the same host, its key stays. The name can't change: agents call its tools by it."

    fun moves(old: String, new: String): Boolean {
        val places = listOf(old, new).map { text -> runCatching { URI(text) }.getOrNull()?.takeIf { it.host != null }?.let { Triple(it.scheme?.lowercase(), it.host.lowercase(), it.port) } }
        return places[0] != null && places[1] != null && places[0] != places[1]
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
