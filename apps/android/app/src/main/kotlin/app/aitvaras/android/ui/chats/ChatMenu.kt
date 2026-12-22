package app.aitvaras.android.ui.chats

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import app.aitvaras.android.R
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatSummary

private enum class Asking { Menu, Name }

/** A chat row's menu as a sheet; what it does happens on the chat's own device. */
@Composable
fun ChatMenu(session: Session, device: PairedDevice, chat: ChatSummary, close: () -> Unit) {
    var asking by remember { mutableStateOf(Asking.Menu) }
    when (asking) {
        Asking.Menu -> Sheet(chat.title, close) {
            ListRow("Rename", symbol = R.drawable.sym_edit, onClick = { asking = Asking.Name })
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
