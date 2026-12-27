package app.aitvaras.android.ui.chats

import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.annotation.DrawableRes
import androidx.compose.animation.core.animateDpAsState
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import app.aitvaras.android.R
import app.aitvaras.android.device.allowLocalNetworkOrOpenSettings
import app.aitvaras.android.device.localNetworkAllowed
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.ActiveCount
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.ChatGlyph
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.Motion
import app.aitvaras.android.ui.PlacePage
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.RestrictedChat
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.dot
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
    var projectMenu by remember { mutableStateOf<String?>(null) }
    val notices = notices(session)
    val nothing = session.devices.all { it.chats.hasLoaded || !it.isOnline } && folders.size <= 1 && folders.all { it.chats.isEmpty() }
    fun toggled(list: List<String>, id: String) = if (id in list) list - id else list + id
    PlacePage("Chats", { IconAction(R.drawable.sym_search, "Search chats", onClick = session::startSearch) }) {
        items(notices, key = { "notice ${it.key}" }) { NoticeRow(it) }
        if (nothing) item(key = "empty") {
            EmptyState("No chats yet", "Press the dragon to start one, or start it on your Mac. It shows up on both.", Modifier.animateItem())
        } else for (folder in folders) {
            val open = folder.id !in closed
            val rows = if (!open) emptyList() else if (folder.id in everything) folder.chats else folder.recent
            val more = open && folder.recent.size < folder.chats.size
            item(key = "project ${folder.id}") {
                FolderRow(folder, open, Modifier.animateItem().boxSlice(first = true, last = rows.isEmpty()), { session.startNewChat(folder.id) }, { projectMenu = folder.id }) {
                    closed = toggled(closed, folder.id)
                }
            }
            itemsIndexed(rows, key = { _, it -> "chat ${it.device} ${it.chat.id}" }) { index, row ->
                ChatRow(
                    row, Modifier.animateItem().boxSlice(last = index == rows.lastIndex && !more), start = CHAT_INDENT, menu = if (row.copy) null else ({ menu = row }),
                    draft = row.chat.id in session.drafts.chats,
                ) { session.open(row) }
            }
            if (more) item(key = "more ${folder.id}") {
                val all = folder.id in everything
                Box(
                    Modifier.animateItem().boxSlice(last = true).fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).clickable(role = Role.Button) { everything = toggled(everything, folder.id) }
                        .heightIn(min = T.Control.touch).padding(start = NAME_INDENT, end = T.Space.md),
                    contentAlignment = Alignment.CenterStart,
                ) { Text(if (all) "Show less" else "Show more", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
            }
            item(key = "end ${folder.id}") { Spacer(Modifier.height(T.Space.sm)) }
        }
        item(key = "new project") {
            Row(
                Modifier.animateItem().boxSlice(first = true, last = true).fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).clickable(role = Role.Button) { session.projectActions.startNew() }
                    .heightIn(min = T.Control.touch).padding(horizontal = T.Space.sm),
                horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
            ) {
                Symbol(R.drawable.sym_create_new_folder, tint = T.Color.Text.secondary())
                Text("New project", color = T.Color.Text.secondary(), style = TypeRole.Row.style())
            }
        }
    }
    session.projects.rows.firstOrNull { it.id == projectMenu }?.let { ProjectMenu(session, it) { projectMenu = null } }
    // As the chat is now: a turn may start while its menu is open.
    menu?.let { held -> session.allChats.firstOrNull { it.device == held.device && it.chat.id == held.chat.id } ?: held }?.let { row -> session.devices.firstOrNull { it.id == row.device }?.let { ChatMenu(session, it, row.chat) { menu = null } } }
}

/** Where a project's name starts, and below it its chats' glyphs, which stand in a wider frame than its icon. */
private val NAME_INDENT = T.Space.sm + 20.dp + T.Space.sm
private val CHAT_INDENT = NAME_INDENT - 4.dp

/** A row's part of its project's box (shell-and-sidebar.md, "Projects as boxes"). The corners follow those of the rows inside. */
@Composable
private fun Modifier.boxSlice(first: Boolean = false, last: Boolean = false): Modifier {
    val inset = T.Space.xs
    val round = T.Radius.lg + inset
    val top = if (first) round else 0.dp
    val bottom by animateDpAsState(if (last) round else 0.dp, Motion.fade(), label = "corner")
    return background(T.Color.Surface.sidebarBox(), RoundedCornerShape(top, top, bottom, bottom))
        .padding(start = inset, end = inset, top = if (first) inset else 0.dp, bottom = if (last) inset else T.Space.xxs)
}

@Composable
private fun FolderRow(folder: ChatFolder, open: Boolean, modifier: Modifier, new: () -> Unit, menu: () -> Unit, toggle: () -> Unit) {
    val turn by animateFloatAsState(if (open) 90f else 0f, Motion.snappy(), label = "chevron")
    val filed = folder.id.isNotEmpty()
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg))
            .combinedClickable(role = Role.Button, onLongClickLabel = if (filed) "Project menu" else null, onLongClick = if (filed) menu else null, onClick = toggle)
            .semantics { stateDescription = if (open) "Open" else "Closed" }.heightIn(min = T.Control.touch).padding(start = T.Space.sm, end = T.Space.md),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            Symbol(folder.glyph.drawable)
            Text(
                folder.name, Modifier.weight(1f, fill = false), color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Row.style(T.FontWeight.semibold),
            )
            ActiveCount(folder.running, folder.waiting)
        }
        if (!open) folder.ended?.let { StateDot(it, Modifier.padding(start = T.Space.sm)) }
        if (filed) IconAction(R.drawable.sym_add, "New chat in ${folder.name}", tint = T.Color.Text.secondary(), size = 19.dp, onClick = new)
        else Spacer(Modifier.width(T.Space.sm))
        Symbol(R.drawable.sym_chevron_right, Modifier.rotate(turn), tint = T.Color.Text.secondary(), size = 18.dp)
    }
}

/** What the chat is doing, in words, until the core's list says more. */
val ChatOnDevice.line: String
    get() = when {
        copy -> "Copy from $deviceName"
        notAllowed -> "$deviceName doesn't allow this phone"
        !online -> "$deviceName is offline"
        chat.state == ChatState.MOVING -> "Moving from $deviceName"
        else -> when (chat.dot) {
            DotState.Running -> "Running on $deviceName"
            DotState.Stuck -> "Not responding on $deviceName"
            DotState.NeedsYou -> "Needs you on $deviceName"
            DotState.Finished -> "Finished on $deviceName"
            DotState.Failed -> "Failed on $deviceName"
            DotState.Stopped -> "Stopped on $deviceName"
            DotState.Seen -> deviceName
        }
    }

/** One chat: its glyph with the state, title, one line, and how long ago (android.md, "Chats"). A [plain] one, a message's hit, has no state. Titles keep full contrast in every state; only the glyph of a copy dims. */
@Composable
fun ChatRow(
    row: ChatOnDevice, modifier: Modifier = Modifier, line: AnnotatedString = AnnotatedString(row.line), plain: Boolean = false, start: Dp = T.Space.md,
    menu: (() -> Unit)? = null, draft: Boolean = false, onClick: () -> Unit,
) {
    // Large text needs the room; nothing is cut then.
    val lines = if (LocalDensity.current.fontScale > 1.3f) 3 else 1
    val away = !row.isLive
    val needs = row.chat.dot == DotState.NeedsYou && !away && !plain
    val radius = T.Radius.lg
    val quiet = if (needs) T.Color.Text.onNeedsYou() else T.Color.Text.secondary()
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(radius)).then(if (needs) Modifier.needsYouRow(radius) else Modifier)
            .combinedClickable(role = Role.Button, onLongClickLabel = if (menu == null) null else "Chat menu", onLongClick = menu, onClick = onClick)
            .heightIn(min = T.Layout.rowHeightTouch).padding(start = start, end = T.Space.md, top = T.Space.sm, bottom = T.Space.sm),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        ChatGlyph(AitvarasGlyph.of(row.chat.glyph).drawable, if (plain) DotState.Seen else row.chat.dot, dim = away)
        Column(Modifier.weight(1f)) {
            Text(
                row.chat.title, color = T.Color.Text.primary(), maxLines = lines, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Row.style(if (row.chat.unseen && !plain) T.FontWeight.semibold else T.FontWeight.medium),
            )
            Text(line, color = quiet, maxLines = lines, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
        }
        if (draft) Symbol(R.drawable.sym_edit, label = "Unsent draft", tint = quiet, size = 14.dp)
        if (row.chat.restricted) Symbol(R.drawable.sym_lock, Modifier.semantics { contentDescription = RestrictedChat.LABEL }, tint = quiet, size = 14.dp)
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
            val text = device.trouble(copies = session.allChats.any { it.copy && it.device == device.id }) ?: continue
            add(Notice("device ${device.id}", R.drawable.sym_cloud, text, null) { session.showDevice(device) })
        }
    }
}

/** Only of a device whose chats are in the list: that another phone is off says nothing. */
private fun PairedDevice.trouble(copies: Boolean) = when (row.link) {
    DeviceLink.OFFLINE -> (if (row.syncsThrough == null) "${row.name} is offline" else "Can't reach ${row.name}").takeIf { copies || chats.rows.isNotEmpty() || row.hasScreen == false }
    DeviceLink.UPDATE_NEEDED -> "${row.name} needs an update"
    else -> null
}

@Composable
private fun NoticeRow(notice: Notice) = Row(
    Modifier.padding(bottom = T.Space.sm).fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg + T.Space.xs)).background(T.Color.Surface.sidebarBox())
        .clickable(role = Role.Button, onClick = notice.press).heightIn(min = T.Control.touch).padding(start = 14.dp, end = if (notice.button == null) 14.dp else T.Space.xxs),
    horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
) {
    Symbol(notice.symbol, tint = T.Color.Text.secondary(), size = 18.dp)
    Text(notice.text, Modifier.weight(1f).padding(vertical = T.Space.xs), color = T.Color.Text.primary(), style = TypeRole.Body.style())
    if (notice.button != null) AitvarasButton(notice.button, kind = ButtonKind.Secondary, small = true, onClick = notice.press)
}
