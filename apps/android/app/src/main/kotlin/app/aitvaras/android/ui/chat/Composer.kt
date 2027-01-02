package app.aitvaras.android.ui.chat

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.intl.Locale as TextLocale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.util.lerp
import app.aitvaras.android.R
import app.aitvaras.android.session.Attachments
import app.aitvaras.android.session.ChatSet
import app.aitvaras.android.session.Draft
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.text
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.MoveRequest
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Usage
import app.aitvaras.android.session.WaitingWay
import app.aitvaras.android.session.clock
import app.aitvaras.android.session.note
import app.aitvaras.android.session.ways
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Dock
import app.aitvaras.android.ui.DockFace
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.Motion
import app.aitvaras.android.ui.SendThenStop
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.chats.Reach
import app.aitvaras.android.ui.chats.rememberChatSet
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.rememberField
import app.aitvaras.android.ui.typing
import app.aitvaras.tokens.AitvarasTokens as T
import android.text.format.DateFormat as AndroidDateFormat
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.HandoverCardView
import uniffi.aitvaras_viewmodels.NextStart
import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.ServerView
import uniffi.aitvaras_viewmodels.StopActions
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TurnAction
import uniffi.aitvaras_viewmodels.UsageLimitOptions

val ChatAgent.title: String
    get() = when (this) {
        ChatAgent.CLAUDE_CODE -> "Claude Code"
        ChatAgent.CODEX -> "Codex"
        ChatAgent.PI -> "Pi"
    }

/** The composer's face of the dock (composer.md; android.md, "Composer"). */
@Composable
fun Composer(session: Session, chat: OpenChat) {
    val device = chat.device ?: return
    val live = chat.transcript.live
    val settings = runSettings(session, chat)
    val summary = chat.summary
    var choosing by remember { mutableStateOf(false) }
    LaunchedEffect(chat, chat.working, live?.context?.windowTokens) { chat.turnMoved() }
    Column(Modifier.fillMaxWidth()) {
        if (session.showsLocalModelWarning && summary?.agent == ChatAgent.PI) LocalModelNotice(session::readLocalModelWarning)
        summary?.servers?.takeIf { it.isNotEmpty() }?.let { servers ->
            ServerLines(servers) { session.act { device.core.endServer(chat.id, it) } }
        }
        summary?.newerModel?.let { newer ->
            NewerModelNotice(
                newer.name,
                remember(device, device.details, summary.agent, summary.account, summary.model) { device.models(summary.agent, summary.account).firstOrNull { it.id == summary.model }?.name } ?: summary.model,
                {
                    session.act {
                        device.core.setChatModel(chat.id, newer.id, summary.effort)
                        chat.modelChanged()
                    }
                },
                { session.act { device.core.keepChatModel(chat.id) } },
            )
        }
        // Before its first rows, the screen says it.
        if (chat.id in device.row.unreadChats && chat.transcript.hasLoaded) UnreadNote()
        Notes(session, chat, device)
        live?.let { now ->
            val rows = chat.subchats.rows
            val start = remember(now, rows) { session.nextStart(now, rows.map { it.row.chat }) } ?: return@let
            StartsByItself(start, { session.setStartsByItself(device, chat.id, true) }) { session.setStartsByItself(device, chat.id, false) }
        }
        DictationLines(session.dictation, chat.written.place)
        val subchats = chat.subchats.rows
        val opened = rememberChatSet(ChatSet.OPEN_STRIP)
        if (subchats.isNotEmpty()) Subchats(
            subchats, chat.id in opened, { opened.toggle(chat.id) }, { it.device?.let { on -> session.open(on, it.id) } },
            { it.device?.let { on -> session.act { on.core.markChatSeen(it.id) } } },
        ) { session.stopAll(device, chat.id) }
        Writer(
            chat.draft, { chat.draft = it }, if (chat.working) "Message for after this turn" else "Message", chat.attachments, { AttachButton(session, chat.attachments) },
            { settings?.let { ModelChip(it, withMode = true) { choosing = true } } }, rememberVoice(session.dictation, chat.written, !chat.sending),
        ) { writes ->
            UsagePill(remember(device.details?.usage, summary?.agent, summary?.account, summary?.model) { Usage.of(device, summary?.agent, summary?.account, summary?.model.orEmpty()) }, live?.context, summary?.agent == ChatAgent.PI, { chat.compact() }.takeIf { summary?.state != ChatState.MOVING })
            // While the user writes it is part of the model's button, which opens the same sheet.
            if (!writes) settings?.let { ModeChip(it) { choosing = true } }
        }
    }
    if (choosing && settings != null) SettingsSheet(settings, { choosing = false })
}

/** The same for a chat that doesn't exist yet. Its options are on the page above. */
@Composable
fun StartComposer(session: Session, chat: NewChat) = Column(Modifier.fillMaxWidth()) {
    if (session.showsLocalModelWarning && chat.agent == ChatAgent.PI) LocalModelNotice(session::readLocalModelWarning)
    DictationLines(session.dictation, chat.written.place)
    Writer(
        chat.draft, { chat.draft = it }, "First message", chat.attachments, { AttachButton(session, chat.attachments) }, {},
        rememberVoice(session.dictation, chat.written, !chat.starting),
    ) { UsagePill(chat.usage, null) }
}

private const val FILES = 0
private const val FIELD = 1
private const val ATTACH = 2
private const val MODEL = 3
private const val TOOLS = 4

/**
 * One line until the user writes: then the text goes above the tools, over
 * the whole width. The field is the same one in both, so it keeps its cursor
 * and the keyboard. Send is the dock's button, at the right. While the user
 * dictates into [voice], that takes the field's place.
 */
@Composable
internal fun Writer(
    text: String, change: (String) -> Unit, hint: String, files: Attachments, attach: @Composable () -> Unit, model: @Composable () -> Unit,
    voice: Voice? = null, tools: @Composable RowScope.(writes: Boolean) -> Unit,
) {
    val speaks = voice?.takesField == true
    var focused by remember { mutableStateOf(false) }
    // Also while the user speaks: the wave and the time get the whole line.
    val writes = focused || speaks || text.isNotEmpty() || files.items.isNotEmpty()
    val open by animateFloatAsState(if (writes) 1f else 0f, Motion.snappy(), label = "writes")
    val seen by animateFloatAsState(if (writes) 1f else 0f, Motion.fade(), label = "model")
    LeavesWithKeyboard(focused, speaks)
    Layout(
        {
            Box { StagedFiles(files) }
            Box {
                Field(text, hint, change, voice?.draft, speaks) { focused = it }
                if (speaks) DictationStrip(voice, Modifier.matchParentSize())
            }
            Box { attach() }
            Box(Modifier.graphicsLayer { alpha = seen }) { if (writes || seen > 0f) model() }
            Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
                tools(writes)
                if (voice != null) MicButton(voice)
            }
        },
        Modifier.fillMaxWidth(),
    ) { children, constraints ->
        val width = constraints.maxWidth
        val inset = 6.dp.roundToPx()
        val touch = T.Control.touch.roundToPx()
        val gap = T.Space.sm.roundToPx()
        val send = inset + touch + inset
        val free = Constraints(maxWidth = width)
        val attached = children[ATTACH].measure(free)
        val end = children[TOOLS].measure(free)
        val left = inset + attached.width
        val chip = children[MODEL].measure(Constraints(maxWidth = (width - left - end.width - gap - send).coerceAtLeast(0)))
        val edge = T.Space.md.roundToPx()
        val staged = children[FILES].measure(Constraints(maxWidth = width - 2 * edge))
        val narrow = width - left - send - (if (end.width > 0) end.width + gap else 0) + inset
        val wide = width - 2 * 20.dp.roundToPx()
        val field = children[FIELD].measure(Constraints.fixedWidth(lerp(narrow.toFloat(), wide.toFloat(), open).roundToInt().coerceAtLeast(0)))
        // The field's own room above and below its text belongs to these.
        val low = 53.dp.roundToPx()
        val above = if (staged.height > 0) edge + staged.height + 9.dp.roundToPx() else 5.dp.roundToPx()
        val height = if (writes) above + field.height + low else maxOf(Dock.height.roundToPx(), field.height + 2 * inset)
        layout(width, height) {
            staged.place(edge, edge)
            field.place(
                lerp((left - T.Space.xs.roundToPx()).toFloat(), 20.dp.toPx(), open).roundToInt(),
                height - field.height - lerp(inset.toFloat(), low.toFloat(), open).roundToInt(),
            )
            val middle = height - inset - touch / 2
            attached.place(inset, middle - attached.height / 2)
            chip.place(left, middle - chip.height / 2)
            end.place(width - send - end.width, middle - end.height / 2)
        }
    }
}

@Composable
private fun Field(text: String, hint: String, change: (String) -> Unit, draft: Draft?, hidden: Boolean, focus: (Boolean) -> Unit) {
    var field by rememberField(text) { draft?.takeCaret() }
    // Dictated text goes where the cursor is.
    SideEffect { draft?.selected = field.selection }
    val style = TypeRole.Row.style().copy(color = T.Color.Text.primary(), lineHeight = 22.sp)
    // A long message scrolls in its field: the chat above it stays readable.
    val most = with(LocalDensity.current) { (LocalWindowInfo.current.containerSize.height * 0.3f).toDp() }.coerceIn(94.dp, 320.dp)
    BasicTextField(
        field,
        typing {
            field = it
            if (it.text != text) change(it.text)
        },
        Modifier.heightIn(min = T.Control.touch, max = most).onFocusChanged { focus(it.isFocused) }
            .then(if (hidden) Modifier.alpha(0f).clearAndSetSemantics {} else Modifier.semantics { contentDescription = hint }.undoesCorrected(draft)),
        visualTransformation = draft?.corrected?.takeIf { it.isNotEmpty() }?.let(::CorrectedLook) ?: VisualTransformation.None,
        // Not disabled: it keeps the cursor and the keyboard's place for when it is back.
        readOnly = hidden,
        textStyle = style, cursorBrush = SolidColor(T.Color.Line.focus()), keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences),
        decorationBox = { inner ->
            Box(Modifier.padding(vertical = 13.dp), contentAlignment = Alignment.CenterStart) {
                if (field.text.isEmpty()) Text(hint, color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = style)
                inner()
            }
        },
    )
}

/** Closing the keyboard ends the writing, so an empty field is one line again. Not while the user [speaks]: that closes it, too. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LeavesWithKeyboard(focused: Boolean, speaks: Boolean) {
    val manager = LocalFocusManager.current
    val shown = WindowInsets.isImeVisible
    var was by remember { mutableStateOf(false) }
    LaunchedEffect(shown, focused, speaks) {
        if (was && !shown && focused && !speaks) manager.clearFocus()
        was = shown && focused && !speaks
    }
}

/** A server the agent started that runs now, with the time so far. */
@Composable
internal fun ServerLine(server: ServerView, stop: () -> Unit) {
    val time = clock(secondsNow(true) - server.startedMs.toLong())
    QuietLine(R.drawable.sym_dns, "${server.title}  $time  ${server.command}") {
        LineButton("Stop", Modifier.semantics { contentDescription = "Stop ${server.title}" }, stop)
    }
}

/** A newer version on the chat's device sends something this phone can't read. */
@Composable
internal fun UnreadNote() = Text(
    "Update this phone to see all of this chat.", Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.md),
    color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
)

/** What waits or stands still in this chat, above the field. */
@Composable
private fun Notes(session: Session, chat: OpenChat, device: PairedDevice) {
    fun turn(action: TurnAction) = session.act { device.core.turnAction(chat.id, action) }
    NoteLines(chat.transcript.live ?: return, ::turn, LimitWays.of(session, device, chat.summary)) { live ->
        Queue(
            live.queue, live.queuePaused, ::turn, working = chat.working, card = live.handover?.card,
            // Renewing and giving back an edit is nothing the user asked for, so a failure says nothing: Save does.
            quietly = { action -> session.act(quiet = true) { device.core.turnAction(chat.id, action) } },
            // The editor opens once the message is held: the agent may have it already, and then the error says so.
            hold = { id, held ->
                session.act {
                    device.core.turnAction(chat.id, TurnAction.HoldQueued(id))
                    held()
                }
            },
            keep = { text -> chat.draft = if (chat.draft.isEmpty()) text else text + "\n" + chat.draft },
        ) { message, text, finished ->
            session.act {
                var saved = false
                try {
                    device.core.turnAction(chat.id, TurnAction.SaveQueued(message.id, text))
                    saved = true
                } finally {
                    finished(saved)
                }
            }
        }
    }
}

/** Everything that stands there at once, in its order. */
@Composable
internal fun NoteLines(live: TranscriptLive, turn: (TurnAction) -> Unit, limits: LimitWays = LimitWays(), queue: @Composable (TranscriptLive) -> Unit) {
    val handover = live.handover?.takeIf { it.card == null }
    if (live.reviewing.isEmpty() && live.servers.isEmpty() && live.queue.isEmpty() && live.stop == null && handover == null) return
    Column(Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
        for (one in live.reviewing) QuietLine(R.drawable.sym_visibility, reviewText("Reviewing ${one.title}", one.reviewing))
        for (one in live.servers) ServerLine(one) { turn(TurnAction.StopServer(one.id)) }
        if (live.queue.isNotEmpty()) queue(live)
        live.stop?.let { StopRow(it, limits, turn) }
        handover?.let { QuietLine(R.drawable.sym_swap_horiz, HandoverWords.line(it), wraps = true) }
    }
}

/** What starts the chat by itself next, or that nothing does. */
@Composable
internal fun StartsByItself(start: NextStart, resume: () -> Unit, stop: () -> Unit) {
    val now = Instant.ofEpochMilli(secondsNow(start is NextStart.WakeUp))
    val locale = TextLocale.current.platformLocale
    Row(Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.sm), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
        Text(start.text(now, ZoneId.systemDefault(), locale), Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        if (start == NextStart.Never) LineButton("Resume", onClick = resume) else LineButton("Don't Continue", onClick = stop)
    }
}

/** In place of the composer: whose copy this is and what leads to the chat itself, or that the chat is archived. */
@Composable
fun InsteadOfComposer(session: Session, chat: OpenChat, why: DockFace.Instead.Why) = Column(Modifier.fillMaxWidth()) {
    val device = chat.device
    if (device != null) KeptMessages(chat.transcript.live?.queue.orEmpty(), why == DockFace.Instead.Why.Archived) { session.act { device.core.turnAction(chat.id, it) } }
    InsteadLine(session, chat, why)
}

/** The messages this phone keeps for an archived or moving chat, which has no composer: their text is nowhere else, and they can be deleted. */
@Composable
internal fun KeptMessages(queue: List<QueuedMessage>, archived: Boolean = true, turn: (TurnAction) -> Unit) {
    val kept = queue.filter { it.waitingOn != null }
    if (kept.isEmpty()) return
    Column(Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
        // These can't be edited, so nothing is kept or saved.
        Queue(kept, false, turn, {}, { _, _ -> }, {}, archived) { _, _, _ -> }
    }
}

@Composable
private fun InsteadLine(session: Session, chat: OpenChat, why: DockFace.Instead.Why) = Row(
    Modifier.fillMaxWidth().heightIn(min = Dock.height).padding(start = 20.dp, end = T.Space.md, top = T.Space.s, bottom = T.Space.s),
    horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
) {
    val device = chat.device
    if (why == DockFace.Instead.Why.Moving) {
        Symbol(R.drawable.sym_swap_horiz, tint = T.Color.Text.secondary(), size = T.Icon.frameMd)
        Text("Moving to another device…", Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Body.style())
        return@Row
    }
    if (why == DockFace.Instead.Why.NoAgent) {
        Symbol(R.drawable.sym_auto_awesome, tint = T.Color.Text.secondary(), size = T.Icon.frameMd)
        Text("Add an agent to start chatting.", Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Body.style())
        if (device != null) AitvarasButton("Add Agent…", kind = ButtonKind.Primary, small = true) { session.addAgent(device) }
        return@Row
    }
    if (device != null) {
        Symbol(R.drawable.sym_archive, tint = T.Color.Text.secondary(), size = 18.dp)
        Text("This chat is archived.", Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Body.style())
        AitvarasButton("Unarchive", small = true) { session.act { device.core.setChatArchived(chat.id, false) } }
        return@Row
    }
    val copy = session.copy(chat.id) ?: return@Row
    val owner = session.devices.firstOrNull { it.id == copy.owner }
    val name = copy.ownerName.ifEmpty { owner?.row?.name ?: "Another device" }
    Symbol(R.drawable.sym_content_copy, tint = T.Color.Text.secondary(), size = 18.dp)
    Text(
        "A copy. " + when {
            owner == null -> "$name is offline."
            // Its list says a moment after the connection whether it still has the chat.
            owner.isCurrent -> if (owner.chats.hasLoaded) "$name runs this chat." else "Getting the chat from $name…"
            owner.row.link == DeviceLink.OFFLINE -> if (owner.row.syncsThrough == null) "$name is offline." else "$name is offline, or this phone can't reach it."
            owner.row.link == DeviceLink.CONNECTING -> owner.awayWords(name)
            else -> "${owner.awayWords(name)}."
        },
        Modifier.weight(1f), color = T.Color.Text.primary(),
        style = TypeRole.Body.style(),
    )
    if (owner?.row?.syncsThrough != null) AitvarasButton("Why?", small = true) { session.showDevice(owner) }
    if (owner?.isOnline == true) {
        if (owner.isBlocked) AitvarasButton("Allow…", small = true) { session.showDevice(owner) }
        else if (owner.chat(chat.id) != null) AitvarasButton("Open on $name", kind = ButtonKind.Primary, small = true) { session.open(owner, chat.id) }
    }
}

/** Messages the agent doesn't have yet (chat.md, "A message into the running turn" and "Queue"). */
@Composable
internal fun Queue(
    queue: List<QueuedMessage>, paused: Boolean, turn: (TurnAction) -> Unit, quietly: (TurnAction) -> Unit, hold: (String, () -> Unit) -> Unit, keep: (String) -> Unit,
    archived: Boolean = false, working: Boolean = false, card: HandoverCardView? = null, save: (QueuedMessage, String, finished: (Boolean) -> Unit) -> Unit,
) {
    var editing by remember { mutableStateOf<QueuedMessage?>(null) }
    val left = remember { mutableStateOf(false) }
    DisposableEffect(Unit) { onDispose { left.value = true } }
    val presses = remember { SendThenStop() }
    if (paused && !working) QuietLine(R.drawable.sym_pause, "Paused. Send one now, or send a message to go on.", wraps = true)
    for (message in queue) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Symbol(if (message.intoTurn) R.drawable.sym_subdirectory_arrow_right else R.drawable.sym_schedule, tint = T.Color.Text.tertiary(), size = T.Icon.frameMd)
            Column(Modifier.weight(1f).padding(horizontal = T.Space.sm)) {
                Text(message.text.lineSequence().firstOrNull().orEmpty(), color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
                val note = message.note(working, paused, card, archived)
                if (note != null) Text(note, color = T.Color.Text.secondary(), style = TypeRole.Caption.style())
            }
            if (message.waitingOn == null) {
                IconAction(R.drawable.sym_edit, "Edit") {
                    hold(message.id) {
                        // Nobody edits it any more, and it would stop the ones behind it.
                        if (left.value) quietly(TurnAction.ReleaseQueued(message.id)) else editing = message
                    }
                }
            }
            IconAction(R.drawable.sym_close, "Delete") { turn(TurnAction.DeleteQueued(message.id)) }
        }
        val ways = message.ways(working, card)
        if (ways.isNotEmpty()) FlowRow(Modifier.padding(start = T.Icon.frameMd + T.Space.sm), horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            for (way in ways) AitvarasButton(way.title, small = true) {
                if (way == WaitingWay.InBetween) presses.sent()
                if (way != WaitingWay.Interrupt || presses.mayStop()) turn(way.action(message.id))
            }
        }
    }
    editing?.let { message ->
        var text by remember(message.id) { mutableStateOf(TextFieldValue(message.text, TextRange(message.text.length))) }
        val done = remember(message.id) { mutableStateOf(false) }
        var saving by remember(message.id) { mutableStateOf(false) }
        val cancelled = remember(message.id) { mutableStateOf(false) }
        // A Save is on its way. Its answer decides what happens to the text.
        val tried = remember(message.id) { mutableStateOf(false) }
        val disposed = remember(message.id) { mutableStateOf(false) }
        val typed = rememberUpdatedState(text.text)
        fun keepTyped() {
            if (!cancelled.value && typed.value.isNotBlank() && typed.value != message.text) keep(typed.value)
        }
        // However the dialog ends, the message doesn't stay held: it would stop the ones behind it.
        DisposableEffect(message.id) {
            onDispose {
                if (!done.value) quietly(TurnAction.ReleaseQueued(message.id))
                // The dialog went away under the user (the queue emptied, the chat was left): what was typed goes to the field.
                disposed.value = true
                if (!done.value && !tried.value) keepTyped()
            }
        }
        // The hold is a lease of a minute in the core, so an app that is killed doesn't keep it (#463).
        LaunchedEffect(message.id) {
            while (true) {
                delay(20_000)
                if (!done.value && !saving) quietly(TurnAction.HoldQueued(message.id))
            }
        }
        fun release() {
            cancelled.value = true
            editing = null
        }
        // Sent or deleted from elsewhere, or its lease ended while the app was in the background: nothing left to edit.
        val gone = queue.none { it.id == message.id }
        LaunchedEffect(gone, tried.value) {
            if (gone && !tried.value) editing = null
        }
        Ask(
            "Edit message", ::release,
            confirm = {
                AitvarasButton("Save", kind = ButtonKind.Primary, enabled = text.text.isNotBlank() && !saving) {
                    saving = true
                    tried.value = true
                    // It closes once the text has arrived, so an unreachable device loses nothing.
                    save(message, text.text) { saved ->
                        saving = false
                        done.value = saved
                        if (saved) {
                            editing = null
                        } else if (disposed.value) {
                            // It failed and the dialog is gone already: the text stays.
                            keepTyped()
                        }
                        tried.value = false
                    }
                }
            },
        ) { WellField(text, "Message", maxLines = 12) { text = it } }
    }
}

/** What the last stopped turn offers (chat.md, "Stopped turns", "Usage limits"). */
@Composable
private fun StopRow(stop: StopActions, ways: LimitWays, turn: (TurnAction) -> Unit) = Column {
    val limit = stop.usageLimit
    FlowRow(horizontalArrangement = Arrangement.spacedBy(T.Space.xs), itemVerticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.padding(end = T.Space.xs), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            Symbol(if (limit == null) R.drawable.sym_pause else R.drawable.sym_hourglass_empty, tint = T.Color.State.stopped(), size = T.Icon.frameSm)
            Text(if (limit == null) stop.reason.ifEmpty { "Stopped by you" } else limitTitle(limit, stop.reason), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
        if (limit == null) {
            if (stop.canRetry) LineButton("Retry") { turn(TurnAction.Retry(stop.afterSeq)) }
            LineButton("Continue") { turn(TurnAction.Continue(stop.afterSeq)) }
        } else {
            // Moving on is the better answer, so it comes first (DS37).
            ways.server?.let { LineButton("Move to $it", onClick = ways.move) }
            for (agent in limit.continueWith) LineButton("Continue with ${agent.title}") { turn(TurnAction.ContinueWith(stop.afterSeq, agent)) }
        }
    }
    if (limit != null) {
        SwitchRow("Continue then", "", limit.autoContinue, limit.continuesAtMs != null || limit.autoContinue) { turn(TurnAction.AutoContinue(it)) }
        if (ways.mac != null) SwitchRow("Keep ${ways.mac} awake until then", "", limit.keepAwake, limit.autoContinue) { turn(TurnAction.KeepAwake(it)) }
    }
}

/** What a usage limit offers besides waiting: the server the chat can move to, and the Mac it runs on, which may sleep before then. */
class LimitWays(val server: String? = null, val mac: String? = null, val move: () -> Unit = {}) {
    companion object {
        fun of(session: Session, device: PairedDevice, chat: ChatSummary?): LimitWays {
            val server = session.moveTargets(device).firstOrNull { it.row.hasScreen == false }
            return LimitWays(server?.row?.name.takeIf { chat != null }, device.row.name.takeIf { device.row.hasScreen != false }) {
                if (server != null && chat != null) session.moving = MoveRequest(chat, device, server)
            }
        }
    }
}

/** "5-hour limit reached. It resets at 20:01.", with the day when that isn't today. The cases are in design/turns.json, "limits". */
fun limitTitle(
    limit: UsageLimitOptions, reason: String,
    now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault(), locale: Locale = Locale.getDefault(),
): String {
    val reached = reason.ifEmpty { "Usage limit reached" }
    val at = limit.continuesAtMs?.let { Instant.ofEpochMilli(it.toLong()).atZone(zone) } ?: return "$reached. It isn't known when it resets."
    val time = at.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale))
    if (at.toLocalDate() == now.atZone(zone).toLocalDate()) return "$reached. It resets at $time."
    val day = at.format(DateTimeFormatter.ofPattern(AndroidDateFormat.getBestDateTimePattern(locale, "EEEEMMMMd"), locale))
    return "$reached. It resets on $day at $time."
}
