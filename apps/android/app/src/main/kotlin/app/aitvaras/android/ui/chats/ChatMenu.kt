package app.aitvaras.android.ui.chats

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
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
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatSummary

private enum class Asking { Menu, Name, Glyph, Move }

/** A chat's menu as a sheet, from its row or its name; what it does happens on the chat's own device. */
@Composable
fun ChatMenu(session: Session, device: PairedDevice, chat: ChatSummary, close: () -> Unit) {
    var asking by remember { mutableStateOf(Asking.Menu) }
    if (asking == Asking.Name) return TextDialog("Rename chat", chat.title, 200, action = "Rename", needsText = true, close = close) {
        session.act { device.core.renameChat(chat.id, it) }
    }
    Sheet(chat.title, close, title = null) {
        Row(
            Modifier.fillMaxWidth().padding(start = T.Space.md, end = T.Space.md, top = T.Space.xs, bottom = T.Space.md),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            ChatGlyph(AitvarasGlyph.of(chat.glyph).drawable, chat.state)
            Column(Modifier.weight(1f)) {
                Text(chat.title, color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style(T.FontWeight.medium))
                Text(session.whereabouts(chat, device.row.name), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
        }
        when (asking) {
            Asking.Menu, Asking.Name -> Menu(session, device, chat, close) { asking = it }
            Asking.Glyph -> FlowRow(Modifier.fillMaxWidth()) {
                for (glyph in AitvarasGlyph.entries.filter { it != AitvarasGlyph.Folder }) Box(if (glyph.id == chat.glyph) Modifier.background(T.Color.Surface.selection(), CircleShape) else Modifier) {
                    IconAction(glyph.drawable, glyph.use) {
                        close()
                        session.act { device.core.setChatGlyph(chat.id, glyph.id) }
                    }
                }
            }
            Asking.Move -> for (target in session.moveTargets(device)) MenuRow(target.row.name, target.row.symbol) {
                close()
                session.moving = MoveRequest(chat, device, target)
            }
        }
    }
}

@Composable
private fun Menu(session: Session, device: PairedDevice, chat: ChatSummary, close: () -> Unit, ask: (Asking) -> Unit) {
    MenuRow("Rename", R.drawable.sym_edit) { ask(Asking.Name) }
    MenuRow("Choose glyph", R.drawable.sym_auto_awesome) { ask(Asking.Glyph) }
    if (session.moveTargets(device).isNotEmpty()) MenuRow("Move to…", R.drawable.sym_swap_horiz) { ask(Asking.Move) }
    MenuRow(if (chat.archived) "Unarchive" else "Archive", R.drawable.sym_archive) {
        close()
        session.act { device.core.setChatArchived(chat.id, !chat.archived) }
    }
    // The chat's device asks before it deletes; its card waits on Activity.
    MenuRow("Delete…", R.drawable.sym_delete, danger = true) {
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
