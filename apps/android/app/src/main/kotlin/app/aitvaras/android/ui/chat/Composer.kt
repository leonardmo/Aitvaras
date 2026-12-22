package app.aitvaras.android.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import java.text.DateFormat
import java.util.Date
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.StopActions
import uniffi.aitvaras_viewmodels.TurnAction
import uniffi.aitvaras_viewmodels.UsageLimitOptions

val ChatAgent.title: String
    get() = when (this) {
        ChatAgent.CLAUDE_CODE -> "Claude Code"
        ChatAgent.CODEX -> "Codex"
    }

/** The panel under the transcript (composer.md; android.md, "Composer"). */
@Composable
fun Composer(session: Session, chat: OpenChat) {
    val device = chat.device ?: return CopyBar(session, chat)
    val shape = RoundedCornerShape(T.Radius.lg)
    val live = chat.transcript.live
    val runs = live?.state?.runs == true
    fun turn(action: TurnAction) = session.act { device.core.turnAction(chat.id, action) }
    Column(
        Modifier.fillMaxWidth().padding(T.Space.sm).clip(shape).background(T.Color.Surface.card()).border(0.5.dp, T.Color.Line.separator(), shape)
            .padding(T.Space.md),
        verticalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        if (chat.summary?.archived == true) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("This chat is archived.", Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                AitvarasButton("Unarchive") { session.act { device.core.setChatArchived(chat.id, false) } }
            }
            return@Column
        }
        live?.reviewing?.forEach { QuietLine(R.drawable.sym_visibility, reviewText("Reviewing ${it.title}", it.reviewing)) }
        if (live != null && live.queue.isNotEmpty()) Queue(live.queue, live.queuePaused, ::turn) { message, text, finished ->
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
        live?.stop?.let { StopRow(it, ::turn) }
        if (live?.automationPaused == true) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Automation paused until you resume or send a message.", Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                AitvarasButton("Resume", kind = ButtonKind.Plain) { turn(TurnAction.Resume) }
            }
        }
        live?.handover?.takeIf { it.card == null }?.let { QuietLine(R.drawable.sym_swap_horiz, HandoverWords.line(it), wraps = true) }
        StagedFiles(chat.attachments)
        var field by rememberField(chat.draft)
        BasicTextField(
            field,
            {
                field = it
                if (it.text != chat.draft) chat.draft = it.text
            },
            Modifier.fillMaxWidth().heightIn(min = T.Control.touch, max = 200.dp).semantics { contentDescription = "Message" },
            textStyle = chatText().copy(color = T.Color.Text.primary()), cursorBrush = SolidColor(T.Color.Text.link()),
            decorationBox = { inner ->
                Box(Modifier.padding(vertical = T.Space.sm), contentAlignment = Alignment.CenterStart) {
                    if (chat.draft.isEmpty()) Text("Message", color = T.Color.Text.tertiary(), style = chatText())
                    inner()
                }
            },
        )
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            AttachButton(session, chat.attachments)
            runSettings(session, chat)?.let { SettingsPill(it, Modifier.weight(1f, fill = false)) }
            val summary = chat.summary
            UsagePill(device.details?.usage?.firstOrNull { it.agent == summary?.agent && it.account == summary?.account }, live?.context)
            Spacer(Modifier.weight(0.01f))
            if (runs) AitvarasButton("Stop") { session.act { device.core.stopChat(chat.id) } }
            val files = chat.attachments
            val something = (chat.draft.isNotBlank() || files.ready.isNotEmpty()) && !files.adding
            if (!runs || something) {
                AitvarasButton(if (runs) "Queue" else "Send", kind = ButtonKind.Primary, enabled = something && !chat.sending) { chat.send() }
            }
        }
    }
}

/** In place of the composer for a copy: whose it is, and what leads to the chat itself. */
@Composable
private fun CopyBar(session: Session, chat: OpenChat) {
    val copy = session.copy(chat.id) ?: return
    val owner = session.devices.firstOrNull { it.id == copy.owner }
    val name = copy.ownerName.ifEmpty { owner?.row?.name ?: "Another device" }
    Row(
        Modifier.fillMaxWidth().padding(T.Space.sm).clip(RoundedCornerShape(T.Radius.lg)).background(T.Color.Surface.card()).heightIn(min = T.Layout.rowHeightTouch)
            .padding(horizontal = T.Space.lg, vertical = T.Space.sm),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        Symbol(R.drawable.sym_content_copy, tint = T.Color.Text.tertiary())
        Text(
            if (owner?.isOnline == true) "A copy. $name runs this chat." else "A copy. $name is offline.", Modifier.weight(1f),
            color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
        )
        if (owner?.isOnline == true) {
            if (owner.isBlocked) AitvarasButton("Allow…") { session.showDevice(owner) }
            else if (owner.chat(chat.id) != null) AitvarasButton("Open on $name", kind = ButtonKind.Primary) { session.open(owner, chat.id) }
        }
    }
}

/** Messages that wait for their turn (chat.md, "Queue"). */
@Composable
private fun Queue(
    queue: List<QueuedMessage>, paused: Boolean, turn: (TurnAction) -> Unit, save: (QueuedMessage, String, finished: (Boolean) -> Unit) -> Unit,
) {
    var editing by remember { mutableStateOf<QueuedMessage?>(null) }
    if (paused) QuietLine(R.drawable.sym_pause, "Paused. Send one now, or send a message to go on.", wraps = true)
    for (message in queue) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Symbol(R.drawable.sym_schedule, tint = T.Color.Text.tertiary(), size = T.Icon.frameMd)
            Column(Modifier.weight(1f).padding(horizontal = T.Space.sm)) {
                Text(message.text.lineSequence().firstOrNull().orEmpty(), color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
                val note = message.waitingOn?.let { "Queued, delivers when $it is online" } ?: if (message.held) "Editing" else null
                if (note != null) Text(note, color = T.Color.Text.secondary(), style = TypeRole.Caption.style())
            }
            if (message.waitingOn == null) {
                if (!message.held) IconAction(R.drawable.sym_bolt, "Stop the running turn and send this message now") { turn(TurnAction.SendQueuedNow(message.id)) }
                IconAction(R.drawable.sym_edit, "Edit") {
                    turn(TurnAction.HoldQueued(message.id))
                    editing = message
                }
            }
            IconAction(R.drawable.sym_close, "Delete") { turn(TurnAction.DeleteQueued(message.id)) }
        }
    }
    editing?.let { message ->
        var text by remember(message.id) { mutableStateOf(TextFieldValue(message.text, TextRange(message.text.length))) }
        val done = remember(message.id) { mutableStateOf(false) }
        var saving by remember(message.id) { mutableStateOf(false) }
        // However the dialog ends, the message doesn't stay held: it would stop the ones behind it.
        DisposableEffect(message.id) {
            onDispose { if (!done.value) turn(TurnAction.ReleaseQueued(message.id)) }
        }
        fun release() {
            editing = null
        }
        AlertDialog(
            onDismissRequest = ::release,
            title = { Text("Edit message", style = TypeRole.Title3.style(T.FontWeight.semibold)) },
            text = { OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), textStyle = chatText()) },
            confirmButton = {
                AitvarasButton("Save", kind = ButtonKind.Primary, enabled = text.text.isNotBlank() && !saving) {
                    saving = true
                    // It closes once the text has arrived, so an unreachable device loses nothing.
                    save(message, text.text) { saved ->
                        saving = false
                        done.value = saved
                        if (saved) editing = null
                    }
                }
            },
            dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain, onClick = ::release) },
        )
    }
}

/** What the last stopped turn offers (chat.md, "Stopped turns", "Usage limits"). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun StopRow(stop: StopActions, turn: (TurnAction) -> Unit) {
    val limit = stop.usageLimit
    Column {
        QuietLine(
            if (limit == null) R.drawable.sym_pause else R.drawable.sym_hourglass_empty, if (limit == null) "Stopped by you" else limitTitle(limit),
            wraps = true, tint = T.Color.State.stopped(),
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(T.Space.xs)) {
            if (limit == null) {
                if (stop.canRetry) AitvarasButton("Retry", kind = ButtonKind.Plain) { turn(TurnAction.Retry(stop.afterSeq)) }
                AitvarasButton("Continue", kind = ButtonKind.Plain) { turn(TurnAction.Continue(stop.afterSeq)) }
            } else {
                for (agent in limit.continueWith) {
                    AitvarasButton("Continue with ${agent.title}", kind = ButtonKind.Plain) { turn(TurnAction.ContinueWith(stop.afterSeq, agent)) }
                }
                if (limit.continuesAtMs != null || limit.autoContinue) {
                    AitvarasButton(if (limit.autoContinue) "Don't continue then" else "Continue then", kind = ButtonKind.Plain) {
                        turn(TurnAction.AutoContinue(!limit.autoContinue))
                    }
                }
            }
        }
    }
}

fun limitTitle(limit: UsageLimitOptions): String {
    val at = limit.continuesAtMs ?: return "Usage limit reached."
    return "Usage limit reached. It resets at ${DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(at.toLong()))}."
}
