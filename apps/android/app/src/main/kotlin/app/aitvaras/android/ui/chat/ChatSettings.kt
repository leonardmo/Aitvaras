package app.aitvaras.android.ui.chat

import app.aitvaras.android.session.ModeLimit
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.AgentChoice
import app.aitvaras.android.session.ChatModels
import app.aitvaras.android.session.ContextSizes
import app.aitvaras.android.session.LocalModelWarnings
import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.MoveRequest
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Usage
import app.aitvaras.android.session.UsageReading
import app.aitvaras.android.session.holding
import app.aitvaras.android.session.id
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.Chip
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.OptionTile
import app.aitvaras.android.ui.Segments
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SheetGroupTitle
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.settings.status
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Instant
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.LocalModel
import uniffi.aitvaras_viewmodels.LocalModelState
import uniffi.aitvaras_viewmodels.ModelServerRow
import uniffi.aitvaras_viewmodels.SwitchNote
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.accountLabel
import uniffi.aitvaras_viewmodels.switchNotes

val ChatMode.title: String
    get() = when (this) {
        ChatMode.ASK -> "Ask"
        ChatMode.AUTO -> "Auto"
        ChatMode.FULL_ACCESS -> "Full access"
    }

val ChatMode.hint: String
    get() = when (this) {
        ChatMode.ASK -> "Asks before every change"
        ChatMode.AUTO -> "Works alone, asks when it’s risky"
        ChatMode.FULL_ACCESS -> "Skips routine questions"
    }

val ChatMode.symbol: Int
    get() = when (this) {
        ChatMode.ASK -> R.drawable.sym_shield
        ChatMode.AUTO -> R.drawable.sym_auto_awesome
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
    val fullAccess: FullAccess = FullAccess(),
    /** Only the agent and its model, for a project's default. */
    val onlyAgent: Boolean = false,
    /** A review: it changes nothing, so there are no permissions to choose. */
    val readsOnly: Boolean = false,
    /** A model of one of the device's model servers, by its choice; it brings its agent along. */
    val setLocal: (String) -> Unit = {},
    /** The chosen one of those, as its server stands now. */
    val local: LocalModel? = null,
    /** Opens the page where the device's model servers are added, where the sheet can go there. */
    val addServer: (() -> Unit)? = null,
    /** Set in a restricted chat, which only local models may read: the way to a cloud model is a new chat without this one's text. */
    val newChat: (() -> Unit)? = null,
    /** Only local models may read it: a restricted chat, or a subchat for one. */
    val restricted: Boolean = newChat != null,
    /** The modes a subchat may have. */
    val modeLimit: ModeLimit? = null,
    /** The accounts to choose from; none for a project's default, which is an agent on any device. */
    val accounts: AccountChoice = AccountChoice(),
    /** A new chat runs on another device, which picks the model when the user doesn't. */
    val leavesToDevice: Boolean = false,
    /** A change of the agent or model waits for the running turn's end. */
    val pending: Boolean = false,
    /** Where a turn reported it. */
    val sizes: ContextSizes = ContextSizes(),
    /** The only agents to choose from, for a subchat that waits for Start; null for all the device has. */
    val agents: List<ChatAgent>? = null,
    /** The model servers to choose from. */
    val servers: List<ModelServerRow>? = device?.details?.modelServers,
) {
    /** The chat's account was removed on its device. */
    val accountGone get() = accounts.running != null && ChatModels.accountGone(agent, accounts.chosen, accounts.all)
}

/** The accounts of the chat's device, and which of them the chat has. */
class AccountChoice(
    val all: List<AgentAccount> = emptyList(),
    /** The chosen one by its id; an agent's first one has the agent's. */
    val chosen: String? = null,
    /** The name that tells the chosen one apart, or null (composer.md, "Pickers"). */
    val label: String? = null,
    /** In a chat that runs: the one it runs on, also while a switch waits. */
    val running: String? = null,
    /** In a chat that runs: what switching to each other one does. */
    val notes: List<SwitchNote> = emptyList(),
    val set: (ChatAgent, String?) -> Unit = { _, _ -> },
) {
    val account get() = all.firstOrNull { it.id == chosen }

    /** What the chosen one's own CLI listed, never another account's; null where the device named no accounts. */
    val models get() = if (all.isEmpty()) null else account?.models.orEmpty()

    /** Tiles, one per account: a segment has no room for what switching does. */
    val tiles get() = running != null || all.any { ChatModels.problem(it.state) != null } || all.groupBy { it.agent }.any { it.value.size > 1 }

    /** Why it can't run there comes before what switching to it does. */
    fun hint(id: String): String = listOfNotNull(
        all.firstOrNull { it.id == id }?.let { ChatModels.problem(it.state) }, if (id == running) "Runs this chat" else notes.firstOrNull { it.account == id }?.full,
    ).joinToString(". ")

    /** An agent nobody set up there isn't offered; a chat that has one keeps it. */
    fun options(agents: List<ChatAgent>, usage: (AgentAccount) -> List<UsageReading> = { emptyList() }): List<Option<String?>> = agents.flatMap { agent ->
        val own = all.filter { it.agent == agent }
        when {
            own.isNotEmpty() -> own.map {
                val used = usage(it)
                Option<String?>(it.id, it.title, hint(it.id), end = if (used.isEmpty()) null else ({ LimitsCapsule(used, spoken = true) }))
            }
            agent == ChatAgent.PI -> listOf(Option(agent.id, "Local", hint(agent.id)))
            all.isEmpty() || agent.id == chosen -> listOf(Option(agent.id, agent.title, hint(agent.id)))
            else -> emptyList()
        }
    }

    companion object {
        fun of(device: PairedDevice?, agent: ChatAgent?, account: String?, live: TranscriptLive? = null, runs: Boolean = false, set: (ChatAgent, String?) -> Unit): AccountChoice {
            val all = device?.details?.accounts.orEmpty()
            val chosen = account ?: agent?.id ?: return AccountChoice(all, set = set)
            val rows = (ChatAgent.entries.map { it.id } + all.map { it.id }).distinct()
            return AccountChoice(
                all, chosen, if (all.size > 1) accountLabel(all, account) else null,
                if (runs) live?.handover?.let { it.fromAccount.ifEmpty { it.from.id } } ?: chosen else null,
                if (runs) switchNotes(rows, chosen, live?.sessions.orEmpty(), live?.handover) else emptyList(), set,
            )
        }
    }
}

/** How long Full access lasts, and what changes that. */
class FullAccess(
    /** Until the user turns it off. */
    val open: Boolean = false,
    val endsMs: Long? = null,
    /** What it lasts with a limit, by the setting on the chat's device. */
    val minutes: Int = 60,
    /** Where the running turn's process is, if the next one's will differ: the sandbox can't follow it. */
    val turnSandboxed: Boolean? = null,
    /** Outside the sandbox now, or from the next turn if that differs. */
    val outside: Boolean = false,
    /** Whether the user may let a local model's agent leave the sandbox, or bring it back. */
    val mayLeave: Boolean = false,
    /** The sandbox changes only between turns. */
    val turnRuns: Boolean = false,
    val leaveSandbox: (Boolean) -> Unit = {},
    val start: (open: Boolean) -> Unit = {},
    /** Only for a chat that exists: a new one has no clock yet. */
    val addHour: (() -> Unit)? = null,
    val end: () -> Unit = {},
) {
    /** "For an hour", "For 15 minutes". */
    val length: String
        get() = when {
            minutes == 60 -> "For an hour"
            minutes % 60 == 0 -> "For ${minutes / 60} hours"
            else -> "For $minutes minutes"
        }

    /** What the dialog's button says: "For an Hour", "For 15 Minutes". */
    val lengthTitle: String get() = length.replace(" hour", " Hour").replace(" minutes", " Minutes")

    /** What the running turn does otherwise than the mode says. */
    val turnNote: String?
        get() = when (turnSandboxed) {
            true -> "This turn stays in the sandbox. The next one runs outside it."
            false -> "This turn still runs outside the sandbox, so it asks about everything."
            null -> null
        }

    companion object {
        /** As the chat's row says. */
        fun of(
            row: ChatSummary, minutes: Int, leaveSandbox: (Boolean) -> Unit = {}, start: (open: Boolean) -> Unit = {},
            addHour: (() -> Unit)? = null, end: () -> Unit = {},
        ) = FullAccess(
            open = row.fullAccessOpen,
            endsMs = row.fullAccessEndsMs?.toLong(),
            minutes = minutes,
            turnSandboxed = row.sandboxed.takeIf { row.sandboxNext != null },
            // While a switch of agents waits, sandboxNext is still about the old one.
            outside = row.mode == ChatMode.FULL_ACCESS && !(row.sandboxNext.takeIf { row.mayLeaveSandbox } ?: row.sandboxed),
            mayLeave = row.mayLeaveSandbox,
            turnRuns = row.state == ChatState.RUNNING || row.state == ChatState.NEEDS_YOU,
            leaveSandbox = leaveSandbox, start = start, addHour = addHour, end = end,
        )
    }
}

private fun PairedDevice.fullAccessMinutes(project: String) = project(project)?.fullAccessMinutes?.toInt() ?: 60

fun runSettings(session: Session, chat: NewChat) = RunSettings(
    chat.device, if (chat.parent == null) session.devices else emptyList(), chat.agent, chat.shownModel, chat.effort, chat.mode,
    { chat.device = it }, { chat.choose(it) }, { chat.choose(it) }, { chat.effort = it }, { chat.choose(it) },
    fullAccess = FullAccess(
        open = chat.fullAccessOpen,
        minutes = chat.device?.fullAccessMinutes(chat.project.id) ?: 60,
        start = { chat.choose(ChatMode.FULL_ACCESS, open = it) },
        end = chat::endFullAccess,
    ),
    setLocal = { chat.chooseLocal(it) }, local = LocalModels.of(chat.device, chat.agent, chat.shownModel),
    addServer = chat.device?.let { { session.showDevice(it) } }, restricted = chat.parent?.chat?.restricted == true, modeLimit = chat.modeLimit,
    leavesToDevice = true, sizes = session.contextSizes,
    accounts = AccountChoice.of(chat.device, chat.agent, chat.account) { agent, account -> chat.choose(agent, account) },
)

/** `null` until the chat's row has arrived. */
fun runSettings(session: Session, chat: OpenChat): RunSettings? {
    val device = chat.device ?: return null
    val row = chat.summary ?: return null
    val core = device.core
    // Marks the change until the running turn is over; the next one has it.
    fun change(what: suspend () -> Unit) = session.act {
        what()
        chat.modelChanged()
    }
    return RunSettings(
        device, (listOf(device) + session.moveTargets(device)).takeIf { it.size > 1 }.orEmpty(), row.agent, row.model, row.effort, row.mode,
        { if (it !== device) session.moving = MoveRequest(row, device, it) },
        {
            change {
                core.setChatAgent(chat.id, it, "", "")
                session.remember(row, agent = it, model = "", effort = "")
            }
        },
        {
            change {
                val effort = if (row.effort in it.efforts) row.effort else ""
                core.setChatModel(chat.id, it.id, effort)
                session.remember(row, row.agent, it.id, effort, account = row.account)
            }
        },
        {
            change {
                core.setChatModel(chat.id, row.model, it)
                // Only the effort: the chat's model wasn't chosen again, and may be a version it was kept on (#637).
                session.remember(row, effort = it)
            }
        },
        {
            session.act {
                core.setChatMode(chat.id, it)
                if (row.agent != ChatAgent.PI) session.remember(row.projectId, mode = it)
            }
        },
        readsOnly = row.readsOnly,
        fullAccess = FullAccess.of(
            row, device.fullAccessMinutes(row.projectId),
            leaveSandbox = { session.act { core.setLeavesSandbox(chat.id, it) } },
            start = { open ->
                session.act {
                    core.setFullAccess(chat.id, open)
                    // Without a limit it is for this chat alone.
                    if (row.agent == ChatAgent.PI) return@act
                    if (open) session.forgetFullAccess(row.projectId) else session.remember(row.projectId, mode = ChatMode.FULL_ACCESS)
                }
            },
            addHour = { session.act { core.addFullAccessHour(chat.id) } },
            end = { session.act { core.endFullAccess(chat.id) } },
        ),
        setLocal = {
            change {
                core.setChatAgent(chat.id, ChatAgent.PI, it, "")
                session.remember(row, ChatAgent.PI, it, "")
            }
        },
        local = LocalModels.of(device, row.agent, row.model),
        addServer = { session.showDevice(device) },
        newChat = if (row.restricted) ({
            session.startNewChat(row.projectId)
            session.closeChat()
        }) else null,
        modeLimit = ModeLimit.of(row),
        accounts = AccountChoice.of(device, row.agent, row.account, chat.transcript.live, runs = true) { agent, account ->
            change {
                core.setChatAgent(chat.id, agent, "", "", account)
                session.remember(row, agent = agent, model = "", effort = "", account = account)
            }
        },
        pending = chat.modelWaits && chat.working, sizes = session.contextSizes,
    )
}

/** Whole minutes left, rounded up, never below 0. */
fun minutesLeft(endsMs: Long, now: Long): Int = ((endsMs - now).coerceAtLeast(0) + 59_999).div(60_000).toInt()

/** The minutes Full access has left, counting down; none while it isn't on or never ends. */
@Composable
private fun minutesLeft(settings: RunSettings): Int? {
    val ends = settings.fullAccess.endsMs?.takeIf { settings.mode == ChatMode.FULL_ACCESS && !settings.fullAccess.open } ?: return null
    var now by remember(ends) { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(ends) {
        while (now < ends) {
            delay((ends - now - 1) % 60_000 + 1)
            now = System.currentTimeMillis()
        }
    }
    return minutesLeft(ends, now)
}

/** No model named: the CLI's own default, or for a new chat the one its device picks. */
private fun RunSettings.unnamed() = ChatModel("", if (leavesToDevice) "Device's choice" else "Default model", "", emptyList(), null, isDefault = true, more = false)

/** The models of the chosen account there: only what its own CLI listed, or the agent's where the device named no accounts. */
@Composable
private fun rememberModels(settings: RunSettings): Result<List<ChatModel>> = remember(
    // The last one goes up with a report of other models: the first may come after the composer opened (#565).
    settings.device, settings.agent, settings.accounts.models, settings.device?.row?.agentsReported,
) {
    val device = settings.device
    val agent = settings.agent
    val own = settings.accounts.models
    if (own != null || device == null || agent == null || agent == ChatAgent.PI) Result.success(own.orEmpty()) else runCatching { device.core.agentModels(agent) }
}

private fun RunSettings.chosen(models: List<ChatModel>) = models.holding(model) ?: models.firstOrNull { it.isDefault }.takeIf { model.isEmpty() && !leavesToDevice }

/** What answers, in its parts. Without a model list, or while the device picks, the model is the agent. */
private class ModelWords(
    val model: String, val account: String?, val effort: String?,
    /** What it ran on isn't there any more, so another has to be picked. */
    val gone: Boolean = false,
)

@Composable
private fun modelWords(settings: RunSettings): ModelWords {
    val models = rememberModels(settings).getOrDefault(emptyList())
    val model = settings.chosen(models)
    if (settings.agent == ChatAgent.PI) {
        val gone = settings.local?.state == LocalModelState.GONE
        return ModelWords(settings.local?.let { if (gone) "${it.name} is gone" else it.name } ?: "Local models", null, null, gone)
    }
    if (settings.accountGone) return ModelWords("Pick an agent", null, null, gone = true)
    if (ChatModels.isRetired(settings.model, models)) return ModelWords("${settings.model} is retired", null, null, gone = true)
    val level = settings.effort.ifEmpty { model?.defaultEffort.orEmpty() }
    return ModelWords(
        model?.name ?: settings.model.ifEmpty { settings.agent?.title ?: "None" }, settings.accounts.label, level.takeIf { it.isNotEmpty() }?.let(::effortTitle),
    )
}

/** "Opus, Medium", or "Opus · Work, Medium" for an additional account. */
@Composable
fun modelTitle(settings: RunSettings): String = with(modelWords(settings)) { listOfNotNull(listOfNotNull(model, account).joinToString(" · "), effort).joinToString(", ") }

/** The same for a choice that belongs to no chat, by the list of [device]. */
@Composable
fun agentTitle(device: PairedDevice?, choice: AgentChoice): String =
    modelTitle(RunSettings(device, emptyList(), choice.agent, choice.model, choice.effort, ChatMode.ASK, {}, {}, {}, {}, {}, onlyAgent = true, local = LocalModels.of(device, choice.agent, choice.model)))

/** What answers, beside the text while the user writes. */
@Composable
fun ModelChip(settings: RunSettings, withMode: Boolean = false, open: () -> Unit) {
    val words = modelWords(settings)
    // In full, whatever there is room for.
    val agent = settings.accounts.account?.title ?: settings.agent?.title
    val spoken = listOfNotNull(
        agent, words.model.takeIf { it != agent }, words.effort, if (settings.pending && !words.gone) "from the next message" else null,
        if (words.gone && !settings.leavesToDevice) "Send waits until you pick another" else null,
        if (withMode) modeWords(settings) else null,
    ).joinToString(", ")
    Box(
        Modifier.clip(CircleShape).clickable(onClickLabel = "Change the chat's settings", role = Role.Button, onClick = open).heightIn(min = T.Control.touch)
            .clearAndSetSemantics {
                contentDescription = spoken
                role = Role.Button
                settings.local?.let { stateDescription = LocalModels.stands(it) }
            },
        contentAlignment = Alignment.Center,
    ) { ModelFace(settings, words, withMode) }
}

/** How many of the account's name and the effort, in this order, have room after the whole model. */
internal fun partsShown(room: Int, model: Int, account: Int, effort: Int) = when {
    model + account + effort <= room -> 2
    model + account <= room -> 1
    else -> 0
}

/** The effort goes first when there is no room, then the account's name; the model is shortened last. */
@Composable
private fun ModelFace(settings: RunSettings, words: ModelWords, withMode: Boolean) {
    Row(
        Modifier.clip(CircleShape).background(T.Color.Fill.secondary()).heightIn(min = T.Control.heightLg).height(IntrinsicSize.Min).padding(start = T.Space.md, end = if (withMode) 0.dp else T.Space.md),
        horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        val symbol = when {
            words.gone -> R.drawable.sym_warning
            settings.pending -> R.drawable.sym_schedule
            settings.agent == ChatAgent.PI -> LocalModels.symbol(settings.device, settings.local)
            else -> R.drawable.sym_cloud
        }
        Symbol(symbol, size = 14.dp)
        val style = TypeRole.Footnote.style(T.FontWeight.medium)
        // Next to the minutes there is no room for the effort.
        val effort = words.effort?.takeIf { settings.mode != ChatMode.FULL_ACCESS }
        Layout({
            Text(words.model, color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = style)
            Text(words.account?.let { " · $it" }.orEmpty(), Modifier.widthIn(max = T.Composer.accountMax), color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = style)
            Text(effort?.let { ", $it" }.orEmpty(), color = T.Color.Text.secondary(), maxLines = 1, style = style)
        }, Modifier.weight(1f, fill = false)) { parts, room ->
            val (account, level) = parts.drop(1).map { it.measure(Constraints()) }
            val whole = parts[0].maxIntrinsicWidth(Constraints.Infinity)
            val shown = listOf(account, level).take(partsShown(room.maxWidth, whole, account.width, level.width))
            val model = parts[0].measure(Constraints(maxWidth = room.maxWidth))
            layout(model.width + shown.sumOf { it.width }, maxOf(model.height, account.height, level.height)) {
                model.place(0, 0)
                shown.fold(model.width) { at, part ->
                    part.place(at, 0)
                    at + part.width
                }
            }
        }
        if (withMode) ModeFace(settings, Modifier.fillMaxHeight().then(if (settings.mode == ChatMode.FULL_ACCESS) Modifier.background(T.Color.Risk.fill()) else Modifier).padding(start = T.Space.s, end = T.Space.md))
    }
}

@Composable
private fun modeWords(settings: RunSettings) = listOfNotNull(
    if (settings.readsOnly) "Read only" else "Permissions: ${settings.mode.title}", if (settings.mode == ChatMode.FULL_ACCESS && settings.fullAccess.open) "no time limit" else null, minutesLeft(settings)?.let { "$it minutes left" },
).joinToString(", ")

/** What it may do, as an icon; in Full access in red with the minutes left, or ∞. Its button while nobody writes: then it is in the model's. */
@Composable
fun ModeChip(settings: RunSettings, open: () -> Unit) {
    val name = modeWords(settings)
    Box(
        Modifier.clip(CircleShape).clickable(onClickLabel = "Change the chat's settings", role = Role.Button, onClick = open).heightIn(min = T.Control.touch)
            .clearAndSetSemantics {
                contentDescription = name
                role = Role.Button
            },
        contentAlignment = Alignment.Center,
    ) { ModeFace(settings, Modifier.background(if (settings.mode == ChatMode.FULL_ACCESS) T.Color.Risk.fill() else T.Color.Fill.secondary(), CircleShape).heightIn(min = T.Control.heightLg).padding(horizontal = T.Space.sm)) }
}

/** The icon has room for a dot at its top right, also without one (composer.md, "Anatomy"). */
@Composable
private fun ModeFace(settings: RunSettings, modifier: Modifier) {
    val risky = settings.mode == ChatMode.FULL_ACCESS
    val left = minutesLeft(settings)
    val unlimited = risky && settings.fullAccess.open
    val ink = if (risky) T.Color.Risk.text() else T.Color.Text.secondary()
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.width(T.Icon.frameMd), contentAlignment = Alignment.Center) { Symbol(if (settings.readsOnly) R.drawable.sym_visibility else settings.mode.symbol, tint = ink, size = 17.dp) }
        if (unlimited || left != null) Text(if (unlimited) "∞" else "${left}m", color = ink, maxLines = 1, style = TypeRole.Footnote.style(T.FontWeight.medium).copy(fontFeatureSettings = "tnum"))
    }
}

/** The agent, model and effort new chats of a project start with. The models are those of [device]. */
@Composable
fun AgentSheet(device: PairedDevice?, chosen: AgentChoice?, close: () -> Unit, set: (AgentChoice) -> Unit, below: @Composable () -> Unit = {}) {
    val choice = chosen ?: AgentChoice(ChatAgent.CLAUDE_CODE)
    SettingsSheet(
        RunSettings(
            device, emptyList(), chosen?.agent, choice.model, choice.effort, ChatMode.ASK, {},
            { set(AgentChoice(it)) }, { set(choice.copy(model = it.id, effort = if (choice.effort in it.efforts) choice.effort else "")) },
            { set(choice.copy(effort = it)) }, {}, onlyAgent = true,
            setLocal = { set(AgentChoice(ChatAgent.PI, it)) }, local = LocalModels.of(device, chosen?.agent, choice.model),
        ),
        close, below,
    )
}

/** Everything a chat is set to, on one sheet (android.md, "Composer"). */
@Composable
fun SettingsSheet(settings: RunSettings, close: () -> Unit, below: @Composable () -> Unit = {}) =
    Sheet(if (settings.onlyAgent) "Model" else "Chat settings", close, title = null) {
        SettingsBody(settings)
        below()
    }

@Composable
internal fun SettingsBody(settings: RunSettings) {
    val models = rememberModels(settings)
    if (!settings.onlyAgent) {
        SheetGroupTitle("Device", first = true)
        // A chat that can't go anywhere else still says where it is.
        val devices = settings.devices.ifEmpty { listOfNotNull(settings.device) }
        Choice(devices.map { Option(it.id, it.row.name, if (it.isOnline && it.isBlocked) "Not allowed" else if (it.isOnline) "" else it.row.status, it.row.symbol) }, settings.device?.id) { id ->
            devices.firstOrNull { it.id == id }?.let(settings.setDevice)
        }
    }
    SheetGroupTitle("Model", first = settings.onlyAgent)
    // Local models only show theirs: which one runs the chat is chosen there.
    val restricted = settings.restricted
    var browsing by remember(settings.agent, settings.device, restricted) { mutableStateOf(restricted || settings.agent == ChatAgent.PI) }
    // An agent nobody set up there isn't offered; a chat that has one keeps it.
    val offered = settings.agents
    val cloud = if (offered != null) offered - ChatAgent.PI else if (restricted || LocalModels.only(settings.device?.details) && settings.agent == ChatAgent.PI) emptyList() else listOf(ChatAgent.CLAUDE_CODE, ChatAgent.CODEX)
    val agents = cloud + listOfNotNull(ChatAgent.PI.takeIf { offered?.contains(it) ?: (browsing || LocalModels.runOn(settings.device)) })
    // A subchat's card has the usage beside each agent, for which a segment has no room.
    val tiles = !restricted && (offered != null || settings.accounts.tiles)
    if (tiles) {
        // Several accounts, or a chat that runs: each says what switching to it does.
        val now = remember { Instant.now() }
        val used = { one: AgentAccount -> UsageReading.of(Usage.of(settings.device, one.agent, one.id.takeIf { it != one.agent.id }, "")?.capsule.orEmpty(), now) }
        OptionList(settings.accounts.options(agents, used), if (browsing) ChatAgent.PI.id else settings.accounts.chosen) { id ->
            browsing = id == ChatAgent.PI.id
            val account = settings.accounts.all.firstOrNull { it.id == id }
            val agent = account?.agent ?: agents.firstOrNull { it.id == id }
            if (agent != null && agent != ChatAgent.PI && id != settings.accounts.chosen) settings.accounts.set(agent, id.takeIf { it != agent.id })
        }
    } else Segments(agents.map { Option<ChatAgent?>(it, if (it == ChatAgent.PI) "Local" else it.title) }, if (browsing) ChatAgent.PI else settings.agent) {
        browsing = it == ChatAgent.PI
        if (it != null && it != ChatAgent.PI && it != settings.agent) settings.setAgent(it)
    }
    if (browsing) LocalTiles(settings.servers, settings.model.takeIf { settings.agent == ChatAgent.PI }, settings.addServer, restricted, settings.setLocal)
    else Models(settings, models)
    settings.newChat?.let { start ->
        SheetLine { Text(RestrictedChat.REASON, Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Body.style()) }
        SheetLine { AitvarasButton("New chat") { start() } }
    }
    if (settings.onlyAgent || settings.readsOnly) return
    SheetGroupTitle("Permissions")
    val full = settings.fullAccess
    // Full access asks for its length first: nothing changes before one is tapped.
    var asksLength by remember(settings.mode) { mutableStateOf(false) }
    // On a local model a dialog asks for it, with what can go wrong.
    val local = settings.agent == ChatAgent.PI
    var asking by remember(settings.mode, local) { mutableStateOf<LocalModelWarnings.Question?>(null) }
    asking?.let { WarningQuestion(it, settings) { asking = null } }
    if (settings.mode == ChatMode.FULL_ACCESS) OptionTile("End Full access", "", false, Modifier.fillMaxWidth().padding(bottom = 6.dp), R.drawable.sym_close) { full.end() }
    OptionList(
        ChatMode.entries.map {
            val line = if (local) LocalModelWarnings.line(it, full.outside) else null
            val allowed = settings.modeLimit?.allows(it) != false
            Option(it, it.title, if (allowed) line ?: it.hint else settings.modeLimit?.reason.orEmpty(), it.symbol, it == ChatMode.FULL_ACCESS, allowed)
        },
        settings.mode,
    ) {
        if (it == settings.mode) return@OptionList
        if (it == ChatMode.FULL_ACCESS && local) asking = LocalModelWarnings.Question.FullAccess
        else if (it == ChatMode.FULL_ACCESS) asksLength = !asksLength else settings.setMode(it)
    }
    if (full.mayLeave) {
        OptionTile(
            if (full.outside) "Back into the sandbox" else "Leave the sandbox…", if (full.turnRuns) "Once this turn has ended" else "", false,
            Modifier.fillMaxWidth().padding(top = 6.dp), if (full.outside) R.drawable.sym_shield else R.drawable.sym_gpp_maybe, enabled = !full.turnRuns,
        ) { if (full.outside) full.leaveSandbox(false) else asking = LocalModelWarnings.Question.LeaveSandbox }
    }
    if (asksLength && !local && settings.mode != ChatMode.FULL_ACCESS) {
        OptionList(
            listOf(Option(false, full.length, "", R.drawable.sym_schedule, true), Option(true, "Until I turn it off", "", R.drawable.sym_all_inclusive, true)),
            null as Boolean?,
        ) { open -> open?.let(full.start) }
    }
    full.turnNote?.let { SheetLine { Text(it, Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Body.style()) } }
    if (settings.mode != ChatMode.FULL_ACCESS) return
    val left = minutesLeft(settings)
    if (full.open || left == null) {
        SheetLine {
            Text(if (full.open) "No time limit" else full.length, Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Body.style())
            if (!full.open) AitvarasButton("No Time Limit") { full.start(true) }
        }
    } else {
        SheetLine {
            Text(
                buildAnnotatedString {
                    append("Ends in ")
                    withStyle(SpanStyle(fontWeight = T.FontWeight.semibold)) { append("$left min") }
                },
                Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Body.style(),
            )
            full.addHour?.let { add -> AitvarasButton("Add an Hour") { add() } }
        }
        SheetLine {
            Spacer(Modifier.weight(1f))
            AitvarasButton("No Time Limit") { full.start(true) }
        }
    }
}

/** Before Full access on a local model, with its two lengths, and the stronger one before leaving the sandbox (composer.md, "Pickers"). */
@Composable
private fun WarningQuestion(question: LocalModelWarnings.Question, settings: RunSettings, close: () -> Unit) {
    val full = settings.fullAccess
    Ask(
        question.title, close,
        confirm = {
            when (question) {
                LocalModelWarnings.Question.FullAccess -> {
                    AitvarasButton("Until I Turn It Off") {
                        close()
                        full.start(true)
                    }
                    AitvarasButton(full.lengthTitle, kind = ButtonKind.Primary) {
                        close()
                        full.start(false)
                    }
                }
                LocalModelWarnings.Question.LeaveSandbox -> AitvarasButton("Leave the Sandbox", kind = ButtonKind.DestructiveConfirm) {
                    close()
                    full.leaveSandbox(true)
                }
            }
        },
    ) { AskText(LocalModelWarnings.message(question, settings.device?.row?.name ?: "its device")) }
}

/** The first of the warnings, above the text field until the user has read it. */
@Composable
internal fun LocalModelNotice(read: () -> Unit) = Row(
    Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.md), horizontalArrangement = Arrangement.spacedBy(T.Space.sm),
    verticalAlignment = Alignment.CenterVertically,
) {
    Text(LocalModelWarnings.FIRST, Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    LineButton("Got It", onClick = read)
}

/** Above the text field while the chat's CLI names a newer model of the kind the chat follows (#637; composer.md, "Newer model"). */
@Composable
internal fun NewerModelNotice(newer: String, current: String, switch: () -> Unit, keep: () -> Unit) = Column(
    Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.md),
) {
    Text("$newer is available.", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
        LineButton("Switch to $newer", onClick = switch)
        LineButton("Keep $current", onClick = keep)
    }
}

/** Two or three beside each other; more than that below each other. */
@Composable
private fun <Value> Choice(options: List<Option<Value>>, chosen: Value, pick: (Value) -> Unit) =
    if (options.size <= 3 && options.all { it.hint.isEmpty() }) Segments(options, chosen, pick = pick) else OptionList(options, chosen, pick)

/** The models under the names of their servers. */
@Composable
internal fun LocalTiles(servers: List<ModelServerRow>?, chosen: String?, addServer: (() -> Unit)?, restricted: Boolean = false, pick: (String) -> Unit) = Column(
    Modifier.padding(top = T.Space.sm).selectableGroup(), verticalArrangement = Arrangement.spacedBy(T.Space.sm),
) {
    if (servers.isNullOrEmpty()) LocalNote(if (servers == null) "Checking…" else "No local models found.")
    if (servers?.isEmpty() == true && addServer != null) Box(Modifier.padding(start = 6.dp)) { LineButton("Add server") { addServer() } }
    val columns = if (LocalDensity.current.fontScale > 1.3f) 1 else 2
    for (server in servers.orEmpty()) {
        SheetGroupTitle(server.name)
        LocalModels.note(server)?.let { LocalNote(it) }
        for (line in server.models.chunked(columns)) Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            for (one in line) {
                val kept = restricted && !one.local
                OptionTile(
                    one.id, if (kept) RestrictedChat.LABEL else LocalModels.hint(one), one.choice == chosen, Modifier.weight(1f).fillMaxHeight(), compact = true,
                    enabled = one.unusable == null && !kept,
                ) { pick(one.choice) }
            }
            repeat(columns - line.size) { Spacer(Modifier.weight(1f)) }
        }
    }
}

/** Text between the tiles starts where theirs does. */
private val TILE_TEXT = 14.dp

@Composable
private fun LocalNote(text: String) = Text(text, Modifier.padding(horizontal = TILE_TEXT, vertical = T.Space.xs), color = T.Color.Text.secondary(), style = TypeRole.Body.style())

@Composable
private fun Models(settings: RunSettings, result: Result<List<ChatModel>>) {
    val models = result.getOrDefault(emptyList())
    val model = settings.chosen(models)
    var all by remember(settings.agent) { mutableStateOf(false) }
    if (models.isEmpty()) return Column(Modifier.padding(top = T.Space.sm).selectableGroup()) {
        // Without a list only the CLI's own default can be picked, also in place of a model from before.
        if (settings.device != null && settings.agent != null) Unnamed(settings)
        Text(
            (result.exceptionOrNull() as? Exception)?.words() ?: "This account hasn't listed its models yet.", Modifier.padding(horizontal = TILE_TEXT, vertical = T.Space.md),
            color = T.Color.Text.secondary(), style = TypeRole.Body.style(),
        )
    }
    val first = models.filterNot { it.more }.ifEmpty { models }
    // The chosen one is always in view.
    val shown = if (all) models else first + listOfNotNull(model?.takeIf { it !in first })
    Column(Modifier.padding(top = T.Space.sm).selectableGroup(), verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        if (settings.leavesToDevice) Unnamed(settings)
        val columns = if (LocalDensity.current.fontScale > 1.3f) 1 else 3
        for (line in shown.chunked(columns)) Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            for (one in line) OptionTile(one.name, modelHint(one, settings.sizes.of(settings.agent, one.id)), one.id == model?.id, Modifier.weight(1f).fillMaxHeight(), compact = true) { settings.setModel(one) }
            repeat(columns - line.size) { Spacer(Modifier.weight(1f)) }
        }
        if (shown.size < models.size) Box(Modifier.padding(start = 6.dp)) { LineButton("More models") { all = true } }
    }
    // A newer model this device can't offer, and why (#637).
    val notes by produceState(emptyList<String>(), settings.device, settings.agent) {
        val agent = settings.agent
        value = if (agent == null || agent == ChatAgent.PI) emptyList() else runCatching { settings.device?.core?.modelUpdateNotes(agent) }.getOrNull().orEmpty()
    }
    for (note in notes) LocalNote(note)
    val efforts = model?.efforts.orEmpty()
    if (efforts.isEmpty()) return
    val chosen = settings.effort.ifEmpty { model?.defaultEffort.orEmpty() }
    val options = efforts.map { Option(it, effortTitle(it)) }
    if (efforts.size > 4 || LocalDensity.current.fontScale > 1.3f) {
        SheetGroupTitle("Effort")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) { for (one in options) Chip(one.title, on = one.value == chosen, height = 40.dp) { settings.setEffort(one.value) } }
    } else Row(
        Modifier.padding(start = TILE_TEXT, top = T.Space.sm), horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Effort", color = T.Color.Text.primary(), style = TypeRole.Body.style())
        Segments(options, chosen, Modifier.weight(1f), small = true, pick = settings.setEffort)
    }
}

@Composable
private fun Unnamed(settings: RunSettings) = settings.unnamed().let { one ->
    OptionTile(one.name, "", settings.model.isEmpty(), Modifier.fillMaxWidth(), compact = true) { settings.setModel(one) }
}

/** "Default", the context's size where a turn reported it, and what the CLI says about it. */
internal fun modelHint(model: ChatModel, size: Long?) =
    listOfNotNull(if (model.isDefault) "Default" else null, size?.let { "${ContextSizes.text(it)} context" }, model.description.ifEmpty { null }).joinToString(". ")

/** A line of a sheet that says something and may have a button. */
@Composable
fun SheetLine(content: @Composable RowScope.() -> Unit) = Row(
    Modifier.fillMaxWidth().padding(start = TILE_TEXT, top = T.Space.sm).heightIn(min = T.Control.touch), horizontalArrangement = Arrangement.spacedBy(T.Space.md),
    verticalAlignment = Alignment.CenterVertically, content = content,
)

private fun effortTitle(effort: String) = when (effort) {
    "" -> "Agent's default"
    "xhigh" -> "Extra high"
    else -> effort.replaceFirstChar { it.uppercase() }
}
