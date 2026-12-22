package app.aitvaras.android.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.settings.status
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel

val ChatMode.title: String
    get() = when (this) {
        ChatMode.ASK -> "Ask"
        ChatMode.AUTO -> "Auto"
        ChatMode.FULL_ACCESS -> "Full access"
    }

val ChatMode.symbol: Int
    get() = when (this) {
        ChatMode.ASK -> R.drawable.sym_shield
        ChatMode.AUTO -> R.drawable.sym_verified
        ChatMode.FULL_ACCESS -> R.drawable.sym_gpp_maybe
    }

/** Where and how a chat runs, for one that runs and for one being written. */
class RunSettings(
    val device: PairedDevice?,
    /** The devices to choose from; empty when the chat has its place. */
    val devices: List<PairedDevice>,
    val agent: ChatAgent?,
    val model: String,
    val effort: String,
    val mode: ChatMode,
    val setDevice: (PairedDevice) -> Unit,
    val setAgent: (ChatAgent) -> Unit,
    val setModel: (ChatModel) -> Unit,
    val setEffort: (String) -> Unit,
    val setMode: (ChatMode) -> Unit,
)

fun runSettings(session: Session, chat: NewChat) = RunSettings(
    chat.device, session.devices, chat.agent, chat.model, chat.effort, chat.mode,
    { chat.device = it }, { chat.choose(it) }, { chat.choose(it) }, { chat.effort = it }, { chat.mode = it },
)

/** `null` until the chat's row has arrived. */
fun runSettings(session: Session, chat: OpenChat): RunSettings? {
    val device = chat.device ?: return null
    val row = chat.summary ?: return null
    val core = device.core
    return RunSettings(
        device, emptyList(), row.agent, row.model, row.effort, row.mode, {},
        { session.act { core.setChatAgent(chat.id, it, "", "") } },
        { session.act { core.setChatModel(chat.id, it.id, if (row.effort in it.efforts) row.effort else "") } },
        { session.act { core.setChatModel(chat.id, row.model, it) } },
        { session.act { core.setChatMode(chat.id, it) } },
    )
}

/** The composer's one settings control: it shows the agent and the mode, and opens the sheet. */
@Composable
fun SettingsPill(settings: RunSettings, modifier: Modifier = Modifier) {
    var open by remember { mutableStateOf(false) }
    val risky = settings.mode == ChatMode.FULL_ACCESS
    Row(
        modifier.clip(RoundedCornerShape(T.Radius.full)).background(if (risky) T.Color.Risk.fill() else T.Color.Fill.secondary())
            .clickable(onClickLabel = "Change the chat's settings", role = Role.Button) { open = true }
            .heightIn(min = T.Control.touch).padding(horizontal = T.Space.md),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        val ink = if (risky) T.Color.Risk.text() else T.Color.Text.primary()
        Symbol(settings.mode.symbol, tint = ink, size = T.Icon.frameMd)
        Text(
            listOfNotNull(settings.agent?.title, settings.mode.title).joinToString(", "), color = ink, maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = TypeRole.Footnote.style(T.FontWeight.medium),
        )
    }
    if (open) SettingsSheet(settings) { open = false }
}

private enum class Step(val title: String) { Device("Device"), Agent("Agent"), Model("Model"), Effort("Effort"), Permissions("Permissions") }

/** One sheet: a row per setting, each opening its list in the same sheet. */
@Composable
private fun SettingsSheet(settings: RunSettings, close: () -> Unit) {
    var step by remember { mutableStateOf<Step?>(null) }
    val models = remember(settings.device, settings.agent) {
        val device = settings.device
        val agent = settings.agent
        if (device == null || agent == null) Result.success(emptyList()) else runCatching { device.core.agentModels(agent) }
    }
    val known = models.getOrDefault(emptyList())
    val model = known.firstOrNull { it.id == settings.model } ?: known.firstOrNull { it.isDefault }.takeIf { settings.model.isEmpty() }
    fun back() {
        step = null
    }
    Sheet(step?.title ?: "Chat settings", { if (step == null) close() else back() }) {
        when (step) {
            null -> Column {
                ListRow("Device", settings.device?.row?.name ?: "None", onClick = if (settings.devices.isEmpty()) null else ({ step = Step.Device })) { if (settings.devices.isNotEmpty()) Opens() }
                ListRow("Agent", settings.agent?.title ?: "None", onClick = { step = Step.Agent }) { Opens() }
                ListRow("Model", model?.name ?: settings.model.ifEmpty { "Agent's default" }, onClick = { step = Step.Model }) { Opens() }
                if (model?.efforts?.isNotEmpty() == true) {
                    ListRow("Effort", effortTitle(settings.effort.ifEmpty { model.defaultEffort.orEmpty() }), onClick = { step = Step.Effort }) { Opens() }
                }
                ListRow("Permissions", settings.mode.title, onClick = { step = Step.Permissions }) { Opens() }
            }
            Step.Device -> OptionList(settings.devices.map { Option(it.id, it.row.name, if (it.isOnline && it.isBlocked) "Not allowed" else it.row.status) }, settings.device?.id) { id ->
                settings.devices.firstOrNull { it.id == id }?.let(settings.setDevice)
                back()
            }
            Step.Agent -> OptionList(ChatAgent.entries.map { Option<ChatAgent?>(it, it.title) }, settings.agent) {
                if (it != null && it != settings.agent) settings.setAgent(it)
                back()
            }
            Step.Model -> {
                val problem = models.exceptionOrNull()
                if (known.isEmpty()) {
                    Text(
                        (problem as? Exception)?.words() ?: "This device hasn't sent its models yet.",
                        Modifier.padding(horizontal = T.Space.lg), color = T.Color.Text.secondary(), style = TypeRole.Body.style(),
                    )
                }
                OptionList(known.map { Option(it.id, it.name, it.description) }, model?.id.orEmpty()) { id ->
                    known.firstOrNull { it.id == id }?.let(settings.setModel)
                    back()
                }
            }
            Step.Effort -> OptionList(model?.efforts.orEmpty().map { Option(it, effortTitle(it)) }, settings.effort.ifEmpty { model?.defaultEffort.orEmpty() }) {
                settings.setEffort(it)
                back()
            }
            Step.Permissions -> OptionList(ChatMode.entries.map { Option(it, it.title, symbol = it.symbol, risky = it == ChatMode.FULL_ACCESS) }, settings.mode) {
                if (it != settings.mode) settings.setMode(it)
                close()
            }
        }
    }
}

@Composable
private fun Opens() = Symbol(R.drawable.sym_chevron_right, tint = T.Color.Text.tertiary())

private fun effortTitle(effort: String) = when (effort) {
    "" -> "Agent's default"
    "xhigh" -> "Extra high"
    else -> effort.replaceFirstChar { it.uppercase() }
}
