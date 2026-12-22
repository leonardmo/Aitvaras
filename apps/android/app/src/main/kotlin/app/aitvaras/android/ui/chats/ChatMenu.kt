package app.aitvaras.android.ui.chats

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import app.aitvaras.android.R
import app.aitvaras.android.session.MoveRequest
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.settings.status
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatSummary

private enum class Asking { Menu, Name, Glyph, Move }

/** A chat row's menu as a sheet; what it does happens on the chat's own device. */
@Composable
fun ChatMenu(session: Session, device: PairedDevice, chat: ChatSummary, close: () -> Unit) {
    var asking by remember { mutableStateOf(Asking.Menu) }
    when (asking) {
        Asking.Menu -> Sheet(chat.title, close) {
            ListRow("Rename", symbol = R.drawable.sym_edit, onClick = { asking = Asking.Name })
            ListRow("Choose glyph", symbol = AitvarasGlyph.of(chat.glyph).drawable, onClick = { asking = Asking.Glyph })
            if (session.moveTargets(device).isNotEmpty()) ListRow("Move to…", symbol = R.drawable.sym_swap_horiz, onClick = { asking = Asking.Move })
            ListRow(if (chat.archived) "Unarchive" else "Archive", symbol = R.drawable.sym_archive, onClick = {
                close()
                session.act { device.core.setChatArchived(chat.id, !chat.archived) }
            })
            // The chat's device asks before it deletes; its card waits on Activity.
            ListRow("Delete…", symbol = R.drawable.sym_delete, onClick = {
                close()
                session.act {
                    device.core.deleteChat(chat.id)
                    session.show(Place.Activity)
                }
            })
        }
        Asking.Glyph -> Sheet("Choose glyph", close) {
            FlowRow(Modifier.fillMaxWidth().padding(horizontal = T.Space.sm)) {
                for (glyph in AitvarasGlyph.entries) Box(if (glyph.id == chat.glyph) Modifier.clip(RoundedCornerShape(T.Radius.sm)).background(T.Color.Surface.selection()) else Modifier) {
                    IconAction(glyph.drawable, glyph.use) {
                        close()
                        session.act { device.core.setChatGlyph(chat.id, glyph.id) }
                    }
                }
            }
        }
        Asking.Move -> Sheet("Move to", close) {
            for (target in session.moveTargets(device)) ListRow(target.row.name, target.row.status, onClick = {
                close()
                session.moving = MoveRequest(chat, device, target)
            })
        }
        Asking.Name -> {
            var name by remember { mutableStateOf(chat.title) }
            AlertDialog(
                onDismissRequest = close,
                title = { Text("Rename chat", style = TypeRole.Title3.style(T.FontWeight.semibold)) },
                text = { OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), singleLine = true) },
                confirmButton = {
                    AitvarasButton("Rename", kind = ButtonKind.Primary, enabled = name.isNotBlank()) {
                        close()
                        session.act { device.core.renameChat(chat.id, name.trim()) }
                    }
                },
                dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain, onClick = close) },
            )
        }
    }
}
