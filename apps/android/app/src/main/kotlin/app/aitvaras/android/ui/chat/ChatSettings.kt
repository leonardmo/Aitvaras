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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.AgentChoice
import app.aitvaras.android.session.MoveRequest
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.settings.status
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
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
    /** The devices to choose from; for a chat that runs, choosing another one moves it. */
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
    /** The mode was chosen during the running turn and applies when it ends. */
    val modeWaits: Boolean = false,
    /** When a running chat's Full access ends, and how to make it last longer. */
    val fullAccessEndsMs: Long? = null,
    val addHour: () -> Unit = {},
    /** Only the agent and its model, for a project's default. */
    val onlyAgent: Boolean = false,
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
        device, (listOf(device) + session.moveTargets(device)).takeIf { it.size > 1 }.orEmpty(), row.agent, row.model, row.effort, row.pendingMode ?: row.mode,
        { if (it !== device) session.moving = MoveRequest(row, device, it) },
        {
            session.act {
                core.setChatAgent(chat.id, it, "", "")
                session.remember(row.projectId, agent = it, model = "", effort = "")
            }
        },
        {
            session.act {
                val effort = if (row.effort in it.efforts) row.effort else ""
                core.setChatModel(chat.id, it.id, effort)
                session.remember(row.projectId, row.agent, it.id, effort)
            }
        },
        {
            session.act {
                core.setChatModel(chat.id, row.model, it)
                session.remember(row.projectId, row.agent, row.model, it)
            }
        },
        {
            session.act {
                core.setChatMode(chat.id, it)
                session.remember(row.projectId, mode = it)
            }
        },
        modeWaits = row.pendingMode != null,
        fullAccessEndsMs = row.fullAccessEndsMs?.toLong(),
        addHour = { session.act { core.addFullAccessHour(chat.id) } },
    )
}

/** Whole minutes left, rounded up, never below 0. */
fun minutesLeft(endsMs: Long, now: Long): Int = ((endsMs - now).coerceAtLeast(0) + 59_999).div(60_000).toInt()

/** The minutes Full access has left, counting down; none while it isn't on or never ends. */
@Composable
private fun minutesLeft(settings: RunSettings): Int? {
    val ends = settings.fullAccessEndsMs?.takeIf { settings.mode == ChatMode.FULL_ACCESS } ?: return null
    var now by remember(ends) { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(ends) {
        while (now < ends) {
            delay((ends - now - 1) % 60_000 + 1)
            now = System.currentTimeMillis()
        }
    }
    return minutesLeft(ends, now)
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
        Symbol(if (settings.modeWaits) R.drawable.sym_schedule else settings.mode.symbol, tint = ink, size = T.Icon.frameMd)
        val left = minutesLeft(settings)
        Text(
            // Next to the minutes there is no room for both, and the header names the agent.
            listOfNotNull(settings.agent?.title.takeIf { left == null }, settings.mode.title).joinToString(", "), Modifier.weight(1f, fill = false), color = ink, maxLines = 2,
            overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(T.FontWeight.medium),
        )
        left?.let {
            Text("$it min", color = if (it <= 5) T.Color.State.needsYou() else ink, maxLines = 1, style = TypeRole.Footnote.style().copy(fontFeatureSettings = "tnum"))
        }
    }
    if (open) SettingsSheet(settings) { open = false }
}

/** The agent, model and effort new chats of a project start with. The models are those of [device]. */
@Composable
fun AgentSheet(device: PairedDevice?, chosen: AgentChoice?, close: () -> Unit, set: (AgentChoice) -> Unit) {
    val choice = chosen ?: AgentChoice(ChatAgent.CLAUDE_CODE)
    SettingsSheet(
        RunSettings(
            device, emptyList(), chosen?.agent, choice.model, choice.effort, ChatMode.ASK, {},
            { set(AgentChoice(it)) }, { set(choice.copy(model = it.id, effort = if (choice.effort in it.efforts) choice.effort else "")) },
            { set(choice.copy(effort = it)) }, {}, onlyAgent = true,
        ),
        close,
    )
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
    Sheet(step?.title ?: if (settings.onlyAgent) "Agent" else "Chat settings", { if (step == null) close() else back() }) {
        when (step) {
            null -> Column {
                if (!settings.onlyAgent) ListRow("Device", settings.device?.row?.name ?: "None", onClick = if (settings.devices.isEmpty()) null else ({ step = Step.Device })) { if (settings.devices.isNotEmpty()) Opens() }
                ListRow("Agent", settings.agent?.title ?: "None", onClick = { step = Step.Agent }) { Opens() }
                ListRow("Model", model?.name ?: settings.model.ifEmpty { "Agent's default" }, onClick = { step = Step.Model }) { Opens() }
                if (model?.efforts?.isNotEmpty() == true) {
                    ListRow("Effort", effortTitle(settings.effort.ifEmpty { model.defaultEffort.orEmpty() }), onClick = { step = Step.Effort }) { Opens() }
                }
                if (!settings.onlyAgent) ListRow("Permissions", if (settings.modeWaits) "${settings.mode.title} from the next turn" else settings.mode.title, onClick = { step = Step.Permissions }) { Opens() }
                minutesLeft(settings)?.let { ListRow("Full access ends in $it min") { AitvarasButton("Add an Hour") { settings.addHour() } } }
            }
            Step.Device -> OptionList(settings.devices.map { Option(it.id, it.row.name, if (it.isOnline && it.isBlocked) "Not allowed" else it.row.status) }, settings.device?.id) { id ->
                settings.devices.firstOrNull { it.id == id }?.let(settings.setDevice)
                close()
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
