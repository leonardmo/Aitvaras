package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.activity.WaitingCardView
import app.aitvaras.android.ui.chat.RiskLine
import app.aitvaras.android.ui.chat.title
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.CancellationException
import uniffi.aitvaras_viewmodels.AgentProgram
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.UpdateTo

/** Add agent gets the CLI itself, or already does. */
internal val AgentProgram.offersInstall get() = update != null || working || card != null

private val ChatAgent.maker get() = if (this == ChatAgent.CODEX) "OpenAI" else "Anthropic"

/** Asks for the newest versions, at most once a day; the rows show the answer. A device with an older Aitvaras can't, and its rows say so. */
@Composable
private fun LookForVersions(device: PairedDevice) = LaunchedEffect(device.row.id) {
    try {
        device.core.agentCopies(true)
    } catch (e: CancellationException) {
        throw e
    } catch (_: Exception) {
    }
}

/** Which Claude Code and Codex a device's chats run, and Aitvaras's own copies of them (devices-and-sign-in.md, "Agent versions"). The words are the core's. */
@Composable
fun AgentVersions(session: Session, device: PairedDevice) {
    LookForVersions(device)
    val programs = device.details?.programs.orEmpty().filter { it.setUp }
    if (programs.isEmpty()) return
    var options by remember { mutableStateOf<ChatAgent?>(null) }
    Group(title = "Agent versions") {
        for (program in programs) ListRow(
            program.title, listOfNotNull(program.line, program.status.takeUnless { program.failed }).joinToString("\n"),
            symbol = R.drawable.sym_cloud, onClick = if (program.goBack != null) ({ options = program.agent }) else null,
            below = if (program.failed) ({ Problem(program) }) else null,
        ) { VersionAction(session, device, program) }
    }
    for (program in programs) VersionCard(session, device, program)
    // It may start updating while the sheet is open: then there is nothing to go back to.
    programs.firstOrNull { it.agent == options }?.let { program ->
        val back = program.goBack ?: return@let
        Sheet(program.title, { options = null }) {
            AskText(program.line, Modifier.padding(start = T.Space.md, end = T.Space.md, bottom = T.Space.sm))
            MenuRow(back, R.drawable.sym_history) {
                options = null
                session.act { device.core.updateAgent(program.agent, UpdateTo.PREVIOUS) }
            }
        }
    }
}

@Composable
private fun VersionAction(session: Session, device: PairedDevice, program: AgentProgram) {
    if (program.working) CircularProgressIndicator(Modifier.size(T.Space.xl), T.Color.Text.secondary(), strokeWidth = T.Space.xxs)
    program.update?.let { label ->
        AitvarasButton(label, enabled = device.isOnline, small = true) { session.act { device.core.updateAgent(program.agent, UpdateTo.NEWEST) } }
    }
}

@Composable
private fun Problem(program: AgentProgram) {
    val status = program.status ?: return
    Box(Modifier.padding(top = T.Space.xs).clip(RoundedCornerShape(T.Radius.smTouch))) { RiskLine(R.drawable.sym_warning, status, status) }
}

/** The card an update waits on, where it can be answered here. */
@Composable
private fun VersionCard(session: Session, device: PairedDevice, program: AgentProgram) {
    val card = device.waitingCards.firstOrNull { it.id == program.card } ?: return
    Box(Modifier.padding(bottom = T.Space.xl)) { WaitingCardView(session, device, card, remember(card.id) { CardInputs() }) }
}

/** A CLI that isn't there, in Add agent: Aitvaras gets its own copy. */
@Composable
internal fun AgentInstall(session: Session, device: PairedDevice, program: AgentProgram) = Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
    Text(
        "${program.agent.title} isn't on ${device.row.name} yet. Aitvaras can get its own copy from ${program.agent.maker}.",
        color = T.Color.Text.secondary(), style = TypeRole.Body.style(),
    )
    if (program.failed) Problem(program) else program.status?.let { Text(it, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
    VersionCard(session, device, program)
    VersionAction(session, device, program)
}
