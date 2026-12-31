package app.aitvaras.android.ui.chats

import androidx.annotation.DrawableRes
import uniffi.aitvaras_viewmodels.ChatState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.device.ask
import app.aitvaras.android.session.MoveRequest
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.ChatGlyph
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.RestrictedQuestion
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.dot
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatSummary

private enum class Asking { Menu, Name, Glyph, Move, CloudModels }

/** A chat's menu as a sheet, from its row or its name; what it does happens on the chat's own device. */
@Composable
fun ChatMenu(session: Session, device: PairedDevice, chat: ChatSummary, close: () -> Unit) {
    var asking by remember { mutableStateOf(Asking.Menu) }
    if (asking == Asking.Name) return RenameChat(session, device, chat, close)
    if (asking == Asking.CloudModels) return RestrictedQuestion(chat, close) { session.act { device.core.liftRestriction(chat.id) } }
    Sheet(chat.title, close, title = null) {
        Row(
            Modifier.fillMaxWidth().padding(start = T.Space.md, end = T.Space.md, top = T.Space.xs, bottom = T.Space.md),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            ChatGlyph(AitvarasGlyph.of(chat.glyph).drawable, chat.dot)
            Column(Modifier.weight(1f)) {
                Text(chat.title, color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style(T.FontWeight.medium))
                val row = ChatOnDevice(device.id, device.row.name, chat, online = device.isCurrent, notAllowed = device.reach == Reach.NOT_ALLOWED)
                Text(if (row.online) session.whereabouts(chat, device.row.name) else row.line, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
        }
        when (asking) {
            Asking.Menu, Asking.Name, Asking.CloudModels -> Menu(session, device, chat, close) { asking = it }
            Asking.Glyph -> GlyphGrid(AitvarasGlyph.entries.firstOrNull { it.id == chat.glyph }, AitvarasGlyph.entries.filter { it != AitvarasGlyph.Folder }) { glyph ->
                close()
                session.act { device.core.setChatGlyph(chat.id, glyph.id) }
            }
            Asking.Move -> for (target in session.moveTargets(device)) MenuRow(target.row.name, target.row.symbol) {
                close()
                session.moving = MoveRequest(chat, device, target)
            }
        }
    }
}

/** The longest title the core takes. */
private const val TITLE_LIMIT = 120

/** Asks for the chat's name, from its menu or its title. The same name changes nothing. */
@Composable
fun RenameChat(session: Session, device: PairedDevice, chat: ChatSummary, close: () -> Unit) =
    TextDialog("Rename chat", chat.title, TITLE_LIMIT, action = "Rename", needsText = true, close = close) {
        session.act { device.core.renameChat(chat.id, it) }
    }

/** What the menu changes on the chat's device. */
enum class ChatChange { Subchat, Rename, Glyph, Move, Archive, Delete }

/** When [change] can be done again, or null when it can be now. The device refuses the same ones (devices-and-sync.md, "Moving a chat"). */
fun ChatSummary.waitsWith(change: ChatChange): String? = when (state) {
    ChatState.MOVING -> "Once it has moved"
    ChatState.NEEDS_YOU -> when (change) {
        ChatChange.Move -> "Once its card is answered"
        ChatChange.Archive, ChatChange.Delete -> TURN_ENDED
        else -> null
    }
    // A move waits for the turn by itself.
    ChatState.RUNNING -> TURN_ENDED.takeIf { change == ChatChange.Archive || change == ChatChange.Delete }
    else -> null
}

private const val TURN_ENDED = "Once this turn has ended"

@Composable
private fun Menu(session: Session, device: PairedDevice, chat: ChatSummary, close: () -> Unit, ask: (Asking) -> Unit) {
    @Composable
    fun Entry(text: String, @DrawableRes symbol: Int, change: ChatChange, danger: Boolean = false, press: () -> Unit) {
        val waits = chat.waitsWith(change)
        // The title says why nothing can be done on a device that is away.
        MenuRow(text, symbol, danger, enabled = device.isCurrent && waits == null, hint = waits.takeIf { device.isCurrent }, onClick = press)
    }
    if (chat.parent == null && !chat.archived) {
        Entry("New subchat", R.drawable.sym_edit_square, ChatChange.Subchat) {
            close()
            session.startNewSubchat(device, chat)
        }
        if (ChatNode(ChatOnDevice(device.id, device.row.name, chat), session.allChats.filter { it.chat.parent == chat.id }).runs) MenuRow("Stop all", R.drawable.sym_cancel) {
            close()
            session.stopAll(device, chat.id)
        }
    }
    Entry("Rename", R.drawable.sym_edit, ChatChange.Rename) { ask(Asking.Name) }
    Entry("Choose glyph", R.drawable.sym_auto_awesome, ChatChange.Glyph) { ask(Asking.Glyph) }
    if (!chat.archived && session.moveTargets(device).isNotEmpty()) Entry("Move to…", R.drawable.sym_swap_horiz, ChatChange.Move) { ask(Asking.Move) }
    if (chat.restricted) MenuRow("Allow cloud models…", R.drawable.sym_lock, enabled = device.isCurrent) { ask(Asking.CloudModels) }
    Entry(if (chat.archived) "Unarchive" else "Archive", R.drawable.sym_archive, ChatChange.Archive) {
        close()
        session.act { device.core.setChatArchived(chat.id, !chat.archived) }
    }
    // The chat's device asks before it deletes; its card waits on Activity.
    Entry("Delete…", R.drawable.sym_delete, ChatChange.Delete, danger = true) {
        close()
        session.act {
            device.core.deleteChat(chat.id)
            session.show(Place.Activity)
        }
    }
}

/** "Website, Home server". */
fun Session.whereabouts(chat: ChatSummary, device: String): String =
    listOfNotNull(projects.rows.firstOrNull { it.id == chat.projectId }?.name, device.ifEmpty { null }).joinToString(", ")
