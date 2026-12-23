package app.aitvaras.android.ui.chats

import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.annotation.DrawableRes
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import app.aitvaras.android.R
import app.aitvaras.android.device.allowLocalNetworkOrOpenSettings
import app.aitvaras.android.device.localNetworkAllowed
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.ChatGlyph
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Motion
import app.aitvaras.android.ui.PlacePage
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.needsYouRow
import app.aitvaras.android.ui.shortAge
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.DeviceLink

/** The Mac's sidebar as the first screen (android.md, "Chats"). */
@Composable
fun ChatsScreen(session: Session) {
    val folders = chatFolders(session.projects.rows, session.allChats.filterNot { it.chat.archived })
    var closed by rememberSaveable { mutableStateOf(listOf<String>()) }
    var everything by rememberSaveable { mutableStateOf(listOf<String>()) }
    var menu by remember { mutableStateOf<ChatOnDevice?>(null) }
    var projectMenu by remember { mutableStateOf<ChatFolder?>(null) }
    val notices = notices(session)
    val nothing = session.devices.all { it.chats.hasLoaded || !it.isOnline } && folders.size <= 1 && folders.all { it.chats.isEmpty() }
    fun toggled(list: List<String>, id: String) = if (id in list) list - id else list + id
    PlacePage("Chats", { IconAction(R.drawable.sym_search, "Search chats", onClick = session::startSearch) }) {
        items(notices, key = { "notice ${it.key}" }) { NoticeRow(it) }
        if (nothing) item(key = "empty") {
            EmptyState("No chats yet", "Press the dragon to start one, or start it on your Mac. It shows up on both.", Modifier.animateItem())
        } else for (folder in folders) {
            val open = folder.id !in closed
            item(key = "project ${folder.id}") {
                FolderRow(folder, open, Modifier.animateItem(), { session.startNewChat(folder.id) }, { projectMenu = folder }) { closed = toggled(closed, folder.id) }
            }
            if (open) rows(session, folder, folder.id in everything, { menu = it }) { everything = toggled(everything, folder.id) }
            item(key = "end ${folder.id}") { Spacer(Modifier.height(T.Space.s)) }
        }
        item(key = "new project") {
            Row(
                Modifier.animateItem().fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).clickable(role = Role.Button) { session.projectActions.startNew() }
                    .heightIn(min = T.Control.touch).padding(start = 34.dp, end = T.Space.md),
                horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
            ) {
                Symbol(R.drawable.sym_create_new_folder, tint = T.Color.Text.secondary(), size = 19.dp)
                Text("New project", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
            }
        }
    }
    projectMenu?.takeIf { it.id.isNotEmpty() }?.let { folder ->
        Sheet(folder.name, { projectMenu = null }) {
            MenuRow("New chat", R.drawable.sym_edit_square) {
                projectMenu = null
                session.startNewChat(folder.id)
            }
            MenuRow("Project settings", R.drawable.sym_settings) {
                projectMenu = null
                session.projectActions.open(folder.id)
            }
        }
    }
    menu?.let { row -> session.devices.firstOrNull { it.id == row.device }?.let { ChatMenu(session, it, row.chat) { menu = null } } }
}

private fun LazyListScope.rows(session: Session, folder: ChatFolder, all: Boolean, menu: (ChatOnDevice) -> Unit, toggle: () -> Unit) {
    items(if (all) folder.chats else folder.recent, key = { "chat ${it.device} ${it.chat.id}" }) { row ->
        ChatRow(row, Modifier.animateItem().padding(bottom = T.Space.xxs), menu = if (row.copy) null else ({ menu(row) })) { session.open(row) }
    }
    if (folder.recent.size < folder.chats.size) item(key = "more ${folder.id}") {
        Box(
            Modifier.animateItem().clip(RoundedCornerShape(T.Radius.lg)).clickable(role = Role.Button, onClick = toggle).heightIn(min = T.Control.touch)
                .padding(start = 52.dp, end = T.Space.md),
            contentAlignment = Alignment.CenterStart,
        ) { Text(if (all) "Show less" else "Show more", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
    }
}

@Composable
private fun FolderRow(folder: ChatFolder, open: Boolean, modifier: Modifier, new: () -> Unit, menu: () -> Unit, toggle: () -> Unit) =
    Row(modifier.fillMaxWidth().heightIn(min = T.Control.touch), verticalAlignment = Alignment.CenterVertically) {
        val turn by animateFloatAsState(if (open) 90f else 0f, Motion.snappy(), label = "chevron")
        Row(
            Modifier.weight(1f).clip(RoundedCornerShape(T.Radius.lg)).combinedClickable(role = Role.Button, onLongClickLabel = "Project menu", onLongClick = menu, onClick = toggle)
                .semantics { stateDescription = if (open) "Open" else "Closed" }.heightIn(min = T.Control.touch).padding(horizontal = T.Space.sm),
            horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
        ) {
            Symbol(R.drawable.sym_chevron_right, Modifier.rotate(turn), tint = T.Color.Text.secondary(), size = 18.dp)
            Symbol(R.drawable.sym_folder, size = 19.dp)
            Text(
                folder.name, Modifier.weight(1f), color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Row.style(T.FontWeight.semibold),
            )
            if (!open) folder.loudest?.let { StateDot(it, size = 11.dp) }
        }
        if (folder.id.isNotEmpty()) IconAction(R.drawable.sym_add, "New chat in ${folder.name}", tint = T.Color.Text.secondary(), size = 19.dp, onClick = new)
    }

/** What the chat is doing, in words, until the core's list says more. */
val ChatOnDevice.line: String
    get() = when {
        copy -> "Copy from $deviceName"
        notAllowed -> "$deviceName doesn't allow this phone"
        !online -> "$deviceName is offline"
        else -> when (chat.state) {
            ChatState.RUNNING -> "Running on $deviceName"
            ChatState.NEEDS_YOU -> "Needs you on $deviceName"
            ChatState.FINISHED -> "Finished on $deviceName"
            ChatState.FAILED -> "Failed on $deviceName"
            ChatState.STOPPED -> "Stopped on $deviceName"
            ChatState.MOVING -> "Moving from $deviceName"
            ChatState.SEEN -> deviceName
        }
    }

/** One chat: its glyph with the state, title, one line, and how long ago (android.md, "Chats"). A [plain] one, a message's hit, has no state. */
@Composable
fun ChatRow(
    row: ChatOnDevice, modifier: Modifier = Modifier, line: AnnotatedString = AnnotatedString(row.line), plain: Boolean = false, menu: (() -> Unit)? = null, onClick: () -> Unit,
) {
    // Large text needs the room; nothing is cut then.
    val lines = if (LocalDensity.current.fontScale > 1.3f) 3 else 1
    val away = row.copy || !row.online
    val needs = row.chat.state == ChatState.NEEDS_YOU && !away && !plain
    val radius = T.Radius.lg
    val quiet = if (needs) T.Color.Text.onNeedsYou() else T.Color.Text.secondary()
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(radius)).then(if (needs) Modifier.needsYouRow(radius) else Modifier)
            .combinedClickable(role = Role.Button, onLongClickLabel = if (menu == null) null else "Chat menu", onLongClick = menu, onClick = onClick)
            .heightIn(min = T.Layout.rowHeightTouch).padding(start = T.Space.md, end = 14.dp, top = T.Space.sm, bottom = T.Space.sm),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        ChatGlyph(AitvarasGlyph.of(row.chat.glyph).drawable, if (plain) ChatState.SEEN else row.chat.state, dim = away)
        Column(Modifier.weight(1f)) {
            Text(
                row.chat.title, Modifier.alpha(if (away) 0.6f else 1f), color = T.Color.Text.primary(), maxLines = lines, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Row.style(if (row.chat.unseen && !plain) T.FontWeight.semibold else T.FontWeight.medium),
            )
            Text(line, color = quiet, maxLines = lines, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
        }
        if (row.copy) Symbol(R.drawable.sym_content_copy, tint = T.Color.Text.secondary(), size = 14.dp)
        Text(shortAge(row.chat.updatedMs), color = quiet, style = TypeRole.Footnote.style())
    }
}

private class Notice(val key: String, @param:DrawableRes val symbol: Int, val text: String, val button: String?, val press: () -> Unit)

/** What the user should know before anything else (android.md, "Chats"). */
@Composable
private fun notices(session: Session): List<Notice> {
    val activity = LocalActivity.current as? ComponentActivity
    var allowed by remember { mutableStateOf(activity?.localNetworkAllowed() ?: true) }
    LifecycleResumeEffect(key1 = activity) {
        allowed = activity?.localNetworkAllowed() ?: true
        onPauseOrDispose {}
    }
    return buildList {
        for (joining in session.devicesToLetIn) add(Notice("join ${joining.id}", R.drawable.sym_devices, "${joining.name.ifEmpty { "A device" }} wants to join", "Review") { session.show(Place.Settings) })
        if (!allowed && activity != null) add(Notice("network", R.drawable.sym_wifi_off, "Android keeps Aitvaras from devices on your network", "Allow") {
            session.act {
                activity.allowLocalNetworkOrOpenSettings()
                allowed = activity.localNetworkAllowed()
            }
        }) else for (device in session.devices) {
            val text = device.trouble ?: continue
            add(Notice("device ${device.id}", R.drawable.sym_cloud, text, null) { session.showDevice(device) })
        }
    }
}

/** Only of a device whose chats are in the list: that another phone is off says nothing. */
private val PairedDevice.trouble
    get() = when (row.link) {
        DeviceLink.OFFLINE -> "${row.name} is offline".takeIf { chats.rows.isNotEmpty() || row.hasScreen == false }
        DeviceLink.UPDATE_NEEDED -> "${row.name} needs an update"
        else -> null
    }

@Composable
private fun NoticeRow(notice: Notice) = Row(
    Modifier.padding(bottom = T.Space.s).fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).background(T.Color.Fill.secondary())
        .clickable(role = Role.Button, onClick = notice.press).heightIn(min = T.Control.touch).padding(start = 14.dp, end = if (notice.button == null) 14.dp else T.Space.xxs),
    horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
) {
    Symbol(notice.symbol, tint = T.Color.Text.secondary(), size = 18.dp)
    Text(notice.text, Modifier.weight(1f).padding(vertical = T.Space.xs), color = T.Color.Text.primary(), style = TypeRole.Body.style())
    if (notice.button != null) AitvarasButton(notice.button, kind = ButtonKind.Secondary, small = true, onClick = notice.press)
}
