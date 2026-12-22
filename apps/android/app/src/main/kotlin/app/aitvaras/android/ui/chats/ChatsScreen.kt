package app.aitvaras.android.ui.chats

import android.text.format.DateUtils
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.T
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasGlyph
import uniffi.aitvaras_viewmodels.ChatState

@Composable
fun ChatsScreen(session: Session) {
    val folders = chatFolders(session.projects.rows, session.devices.map { DeviceChats(it.row.id, it.row.name, it.chats.rows) })
    val closed = remember { mutableStateMapOf<String, Boolean>() }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = WindowInsets.safeDrawing.asPaddingValues()) {
        item(key = "title") {
            Row(
                Modifier.padding(T.Space.lg),
                horizontalArrangement = Arrangement.spacedBy(T.Space.sm),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Symbol(R.drawable.dragon_head, tint = T.Palette.Ember.orange, size = T.TextTouch.title1)
                Text("Aitvaras", color = T.Color.Text.primary(), style = TypeRole.Title2.style(T.FontWeight.semibold))
            }
        }
        for (folder in folders) {
            val isClosed = closed[folder.id] ?: false
            item(key = "project ${folder.id}") {
                FolderRow(folder, isClosed) { closed[folder.id] = !isClosed }
            }
            if (!isClosed) items(folder.chats, key = { "chat ${it.device} ${it.chat.id}" }) { ChatRow(it) }
        }
    }
}

@Composable
private fun FolderRow(folder: ChatFolder, closed: Boolean, onToggle: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onToggle).heightIn(min = T.Control.touch).padding(horizontal = T.Space.lg),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Symbol(if (closed) R.drawable.sym_chevron_right else R.drawable.sym_expand_more, label = if (closed) "Open" else "Close", tint = T.Color.Text.secondary())
        Text(
            folder.name, Modifier.weight(1f), color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = TypeRole.Body.style(T.FontWeight.semibold),
        )
        if (closed) folder.loudest?.let { StateDot(it) }
    }
}

@Composable
private fun ChatRow(row: ChatOnDevice) {
    val context = LocalContext.current
    Row(
        Modifier.fillMaxWidth().heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.lg, vertical = T.Space.xs),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            Symbol(context.glyph(AitvarasGlyph.of(row.chat.glyph)))
            StateDot(row.chat.state, Modifier.align(Alignment.BottomEnd))
        }
        Column(Modifier.weight(1f)) {
            Text(
                row.chat.title, color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Body.style(if (row.chat.unseen) T.FontWeight.semibold else T.FontWeight.regular),
            )
            Text(
                row.deviceName, color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Footnote.style(),
            )
        }
        Text(
            DateUtils.getRelativeTimeSpanString(row.chat.updatedMs.toLong(), System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE).toString(),
            color = T.Color.Text.secondary(), style = TypeRole.Caption.style(),
        )
    }
}

private fun android.content.Context.glyph(glyph: AitvarasGlyph): Int =
    resources.getIdentifier("sym_${glyph.symbol}", "drawable", R::class.java.`package`!!.name).takeIf { it != 0 } ?: R.drawable.sym_chat
