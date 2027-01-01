package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.TextFieldValue
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.devicesForCommands
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.chat.QuietLine
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.CancellationException

private enum class Choosing { Project, Device }

/** One exact command for a project's folder on one device, so that chats on Pi there stop asking for it. */
@Composable
internal fun AllowCommand(session: Session, close: () -> Unit) {
    val projects = session.projects.rows
    var picked by rememberSaveable { mutableStateOf(projects.firstOrNull { !it.isGeneral }?.id ?: projects.firstOrNull()?.id) }
    var on by rememberSaveable { mutableStateOf<String?>(null) }
    var command by remember { mutableStateOf(TextFieldValue()) }
    var choosing by remember { mutableStateOf<Choosing?>(null) }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    // Either may be gone meanwhile.
    val project = projects.firstOrNull { it.id == picked }
    val devices = project?.let { session.devicesForCommands(it.id) }.orEmpty()
    // It stays the one that was shown: out of reach, no other takes its place by itself.
    val device = if (on == null) devices.firstOrNull() else devices.firstOrNull { it.id == on }
    LaunchedEffect(device) { if (device != null) on = device.id }
    val asks = devices.size > 1 || device == null && devices.isNotEmpty()
    fun add() {
        if (project == null || device == null) return
        busy = true
        problem = null
        session.act {
            try {
                device.core.allowCommand(project.id, command.text.trim())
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
        when (choosing) {
            Choosing.Project -> OptionList(projects.map { Option<String?>(it.id, it.name) }, picked) {
                picked = it
                if (it == null || session.devicesForCommands(it).none { device -> device.id == on }) on = null
                choosing = null
            }
            Choosing.Device -> OptionList(devices.map { Option<String?>(it.id, it.row.name, symbol = it.row.symbol) }, device?.id) {
                on = it
                choosing = null
            }
            null -> {
                AskText("Chats on Pi run exactly this command in the project's folder without asking. ${RequestContent.LIST_NOTE}")
                Group {
                    ListRow("Project", onClick = { choosing = Choosing.Project }) { Next(project?.name ?: "Choose a project") }
                    if (asks) ListRow("Device", onClick = { choosing = Choosing.Device }) { Next(device?.row?.name ?: "Choose a device") }
                }
                if (!asks) AskText(device?.let { "For its folder on ${it.row.name}." } ?: "No device that can be reached has a folder for this project.")
                WellField(command, "Command, such as npm test", keyboard = KeyboardOptions(autoCorrectEnabled = false), mono = true) { command = it }
                problem?.let { QuietLine(R.drawable.sym_error, it, wraps = true, tint = T.Color.State.failed()) }
                AitvarasButton(
                    if (busy) "Allowing…" else "Allow", Modifier.fillMaxWidth(), ButtonKind.Primary,
                    enabled = !busy && device != null && command.text.isNotBlank(), onClick = ::add,
                )
            }
        }
    }
}
