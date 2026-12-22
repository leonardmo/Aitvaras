package app.aitvaras.android.ui.chats

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.age
import app.aitvaras.android.ui.chat.LineButton
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatState

@Composable
fun ChatsScreen(session: Session) {
    val folders = chatFolders(session.projects.rows, session.allChats.filterNot { it.chat.archived })
    val closed = remember { mutableStateMapOf<String, Boolean>() }
    val everything = remember { mutableStateMapOf<String, Boolean>() }
    var menu by remember { mutableStateOf<ChatOnDevice?>(null) }
    var projectMenu by remember { mutableStateOf<ChatFolder?>(null) }
    Box(Modifier.fillMaxSize()) {
    // The last rows stay clear of the New chat button.
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = T.Control.touch * 2)) {
        item(key = "title") {
            Row(
                Modifier.padding(start = T.Space.lg, end = T.Space.xs, top = T.Space.sm, bottom = T.Space.sm),
                horizontalArrangement = Arrangement.spacedBy(T.Space.sm),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Symbol(R.drawable.dragon_head, tint = T.Palette.Ember.orange, size = T.TextTouch.title1)
                Text("Aitvaras", Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Title2.style(T.FontWeight.semibold))
                IconAction(R.drawable.sym_search, "Search chats", onClick = session::startSearch)
            }
        }
        for (folder in folders) {
            val isClosed = closed[folder.id] ?: false
            item(key = "project ${folder.id}") {
                FolderRow(folder, isClosed, { session.startNewChat(folder.id) }, { projectMenu = folder }) { closed[folder.id] = !isClosed }
            }
            if (isClosed) continue
            val shown = if (everything[folder.id] == true) folder.chats else folder.recent
            items(shown, key = { "chat ${it.device} ${it.chat.id}" }) { row ->
                ChatRow(row, { if (!row.copy) menu = row }) { session.open(row) }
            }
            if (folder.recent.size < folder.chats.size) item(key = "more ${folder.id}") {
                val all = everything[folder.id] == true
                Box(Modifier.padding(horizontal = T.Space.sm)) { LineButton(if (all) "Show less" else "Show more") { everything[folder.id] = !all } }
            }
        }
        item(key = "new project") { Box(Modifier.padding(horizontal = T.Space.sm)) { LineButton("New project…") { session.projectActions.startNew() } } }
    }
    Row(
        Modifier.align(Alignment.BottomEnd).padding(T.Space.lg).clip(RoundedCornerShape(T.Radius.full)).background(T.Color.Accent.primary().horizontal())
            .clickable(role = Role.Button) { session.startNewChat() }.heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.xl),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        Symbol(R.drawable.sym_edit_square, tint = T.Color.Text.onAccent())
        Text("New chat", color = T.Color.Text.onAccent(), style = TypeRole.Body.style(T.FontWeight.semibold))
    }
    }
    projectMenu?.takeIf { it.id.isNotEmpty() }?.let { folder ->
        Sheet(folder.name, { projectMenu = null }) {
            ListRow("New chat", symbol = R.drawable.sym_edit_square, onClick = {
                projectMenu = null
                session.startNewChat(folder.id)
            })
            ListRow("Project settings", symbol = R.drawable.sym_settings, onClick = {
                projectMenu = null
                session.projectActions.open(folder.id)
            })
        }
    }
    menu?.let { row -> session.devices.firstOrNull { it.id == row.device }?.let { ChatMenu(session, it, row.chat) { menu = null } } }
}

@Composable
private fun FolderRow(folder: ChatFolder, closed: Boolean, onNew: () -> Unit, onMenu: () -> Unit, onToggle: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().combinedClickable(onLongClickLabel = "Project menu", onLongClick = onMenu, onClick = onToggle).heightIn(min = T.Control.touch).padding(start = T.Space.lg, end = T.Space.xs),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Symbol(if (closed) R.drawable.sym_chevron_right else R.drawable.sym_expand_more, label = if (closed) "Open" else "Close", tint = T.Color.Text.secondary())
        Text(
            folder.name, Modifier.weight(1f), color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = TypeRole.Body.style(T.FontWeight.semibold),
        )
        if (closed) folder.loudest?.let { StateDot(it) }
        if (folder.id.isNotEmpty()) IconAction(R.drawable.sym_add, "New chat in ${folder.name}", onClick = onNew)
    }
}

@Composable
fun ChatRow(row: ChatOnDevice, onMenu: () -> Unit, trailing: String = age(row.chat.updatedMs), onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(if (row.chat.state == ChatState.NEEDS_YOU) T.Color.State.needsYouRow() else Color.Transparent)
            .combinedClickable(onLongClickLabel = "Chat menu", onLongClick = onMenu, onClick = onClick).heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.lg, vertical = T.Space.xs),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            Symbol(AitvarasGlyph.of(row.chat.glyph).drawable)
            StateDot(row.chat.state, Modifier.align(Alignment.BottomEnd))
        }
        Column(Modifier.weight(1f)) {
            Text(
                row.chat.title, color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Body.style(if (row.chat.unseen) T.FontWeight.semibold else T.FontWeight.regular),
            )
            Text(
                row.deviceName + if (!row.online) ", offline" else if (row.copy) ", copy" else "", color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Footnote.style(),
            )
        }
        Text(
            trailing,
            color = T.Color.Text.secondary(), style = TypeRole.Caption.style(),
        )
    }
}
