package app.aitvaras.android.ui.chats

import android.content.Context
import android.provider.Settings
import android.text.format.DateFormat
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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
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
import app.aitvaras.android.session.ChatSet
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
import app.aitvaras.android.ui.angled
import app.aitvaras.android.ui.chat.RestrictedChat
import app.aitvaras.android.ui.chat.steady
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.dot
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.needsYouRow
import app.aitvaras.android.ui.settings.unreadNotice
import app.aitvaras.android.ui.shortAge
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import java.util.Date
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.ProjectStatus

/** The Mac's sidebar as the first screen (android.md, "Chats"). */
@Composable
fun ChatsScreen(session: Session) {
    val folders = chatFolders(session.projects.rows, session.allChats)
    val folded = rememberChatSet(ChatSet.FOLDED)
    var closed by rememberSaveable { mutableStateOf(listOf<String>()) }
    var everything by rememberSaveable { mutableStateOf(listOf<String>()) }
    var archives by rememberSaveable { mutableStateOf(listOf<String>()) }
    var menu by remember { mutableStateOf<ChatOnDevice?>(null) }
    var projectMenu by remember { mutableStateOf<String?>(null) }
    val notices = notices(session)
    val list = rememberLazyListState()
    val order = rememberProjectOrder(list)
    val filed = folders.map { it.id }.filter { it.isNotEmpty() }
    val general = session.projects.rows.firstOrNull { it.isGeneral }?.id
    val line by remember(filed) { derivedStateOf { ProjectOrder.lineBelow(filed, order.dragged, order.target(filed)) } }
    fun drop() {
        val (moved, target) = (order.dragged ?: return) to (order.target(filed) ?: return)
        session.act { session.core.moveProject(moved, target) }
    }
    val nothing = session.devices.all { it.chats.hasLoaded || !it.isOnline } && folders.size <= 1 && folders.all { it.chats.isEmpty() && it.archived.isEmpty() }
    fun toggled(list: List<String>, id: String) = if (id in list) list - id else list + id
    PlacePage("Chats", { IconAction(R.drawable.sym_search, "Search chats", onClick = session::startSearch) }, list) {
        items(notices, key = { "notice ${it.key}" }) { NoticeRow(it) }
        if (nothing) item(key = "empty") {
            EmptyState("No chats yet", "Press the dragon to start one, or start it on your Mac. It shows up on both.", Modifier.animateItem(), gray = false)
        } else for (folder in folders) {
            val open = folder.id !in closed
            val (all, recent) = folder.all to folder.recent
            val rows = if (!open) emptyList() else (if (folder.id in everything) all else recent).flatMap { node ->
                val fold = if (node.subchats.isEmpty()) null else SubchatFold(node.subchats.size, node.row.chat.id in folded, node.status(session.foldedStatus))
                listOf(ListedChat(node.row, fold)) + if (fold?.closed == true) emptyList() else node.subchats.map { ListedChat(it, below = true) }
            }
            val more = open && recent.size < all.size
            val archive = open && folder.archived.isNotEmpty()
            val archived = if (archive && folder.id in archives) folder.archived else emptyList()
            item(key = ProjectOrder.headKey(folder.id)) {
                val heading = if (folder.id.isEmpty()) Modifier else Modifier.projectHeading(folder.id, order, folder.id != general, { projectMenu = folder.id }, ::drop)
                // Held, it goes where the finger is, without catching up.
                val place = if (order.dragged == folder.id) Modifier.held(folder.id, order) else Modifier.animateItem()
                FolderRow(folder, if (open) null else folder.status(session.projectStatus), open, place.boxSlice(first = true, last = rows.isEmpty() && !archive), heading, { session.startNewChat(folder.id) }) {
                    closed = toggled(closed, folder.id)
                }
            }
            itemsIndexed(rows, key = { _, it -> "chat ${it.row.device} ${it.row.chat.id}" }) { index, (row, fold, below) ->
                ChatRow(
                    row, Modifier.animateItem().boxSlice(last = index == rows.lastIndex && !more && !archive), start = if (below) SUBCHAT_INDENT else CHAT_INDENT, menu = if (!row.copy || session.devices.any { it.id == row.device }) ({ menu = row }) else null,
                    draft = row.chat.id in session.drafts.chats, runs = session.commandsOf(row.device)?.running(row.chat.id) != null, fold = fold, toggleFold = { folded.toggle(row.chat.id) },
                ) { session.open(row) }
            }
            if (more) item(key = "more ${folder.id}") {
                val everyOne = folder.id in everything
                QuietRow(if (everyOne) "Show less" else "Show more", Modifier.animateItem().boxSlice(last = !archive)) { everything = toggled(everything, folder.id) }
            }
            if (archive) item(key = "archive ${folder.id}") {
                QuietRow("Archived (${folder.archived.size})", Modifier.animateItem().boxSlice(last = archived.isEmpty()), open = archived.isNotEmpty()) { archives = toggled(archives, folder.id) }
            }
            itemsIndexed(archived, key = { _, it -> "chat ${it.device} ${it.chat.id}" }) { index, row ->
                ChatRow(
                    row, Modifier.animateItem().boxSlice(last = index == archived.lastIndex), start = CHAT_INDENT, menu = if (!row.copy || session.devices.any { it.id == row.device }) ({ menu = row }) else null,
                    draft = row.chat.id in session.drafts.chats, runs = session.commandsOf(row.device)?.running(row.chat.id) != null,
                ) { session.open(row) }
            }
            item(key = "end ${folder.id}") {
                Box(Modifier.fillMaxWidth().height(T.Space.sm), contentAlignment = Alignment.Center) {
                    if (line == folder.id && folder.id.isNotEmpty()) Box(Modifier.fillMaxWidth().height(T.Space.xxs).clip(CircleShape).background(T.Color.Accent.primary().angled(100f)))
                }
            }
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
    menu?.let(session.allChats::now)?.let { row -> session.devices.firstOrNull { it.id == row.device }?.let { ChatMenu(session, it, row.chat, row.copy) { menu = null } } }
}

/** Where a project's name starts, and below it its chats' glyphs, which stand in a wider frame than its icon. */
private val NAME_INDENT = T.Space.sm + 20.dp + T.Space.sm
private val CHAT_INDENT = NAME_INDENT - 4.dp

/** A subchat's glyph starts where its parent's title does. */
private val SUBCHAT_INDENT = CHAT_INDENT + 28.dp + T.Space.md

/** A parent's chevron: how many subchats it has, and what it shows for them while they are folded. */
class SubchatFold(val count: Int, val closed: Boolean, val status: ProjectStatus?)

private data class ListedChat(val row: ChatOnDevice, val fold: SubchatFold? = null, val below: Boolean = false)

@Composable
internal fun rememberChatSet(key: String): ChatSet {
    val context = LocalContext.current
    return remember(key) { ChatSet(context.getSharedPreferences("subchats", Context.MODE_PRIVATE), key) }
}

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

/** A quiet line at the end of a box. One that folds says whether it is [open]. */
@Composable
private fun QuietRow(text: String, modifier: Modifier, open: Boolean? = null, press: () -> Unit) = Row(
    modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).clickable(role = Role.Button, onClick = press)
        .semantics { if (open != null) stateDescription = if (open) "Open" else "Closed" }.heightIn(min = T.Control.touch).padding(start = NAME_INDENT, end = T.Space.md),
    verticalAlignment = Alignment.CenterVertically,
) {
    Text(text, Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    if (open != null) {
        val turn by animateFloatAsState(if (open) 90f else 0f, Motion.snappy(), label = "chevron")
        Symbol(R.drawable.sym_chevron_right, Modifier.rotate(turn), tint = T.Color.Text.secondary(), size = T.Icon.frameSm)
    }
}

/** A project's heading. Closed, its icon has the most urgent [status] of its chats, as a chat's glyph has its state. */
@Composable
internal fun FolderRow(folder: ChatFolder, status: ProjectStatus?, open: Boolean, modifier: Modifier, heading: Modifier, new: () -> Unit, toggle: () -> Unit) {
    val turn by animateFloatAsState(if (open) 90f else 0f, Motion.snappy(), label = "chevron")
    val filed = folder.id.isNotEmpty()
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg))
            .clickable(role = Role.Button, onClick = toggle).then(heading)
            .semantics { stateDescription = if (open) "Open" else "Closed" }.heightIn(min = T.Control.touch).padding(start = T.Space.sm, end = T.Space.md),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            Box {
                Symbol(folder.glyph.drawable)
                if (status != null) StateDot(status.kind.dot, Modifier.align(Alignment.BottomEnd).offset(T.Space.xxs, T.Space.xxs), label = status.text)
            }
            Text(
                folder.name, Modifier.weight(1f, fill = false), color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Row.style(T.FontWeight.semibold),
            )
            ActiveCount(folder.running, folder.waiting)
        }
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
        !online -> away ?: "$deviceName is offline"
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

/** A mark at the end of a chat's row. */
private val MARK = 14.dp

/** One chat: its glyph with the state, title, one line, and how long ago (android.md, "Chats"). A [plain] one, a message's hit, has no state. Titles keep full contrast in every state; only the glyph of a copy dims. */
@Composable
fun ChatRow(
    row: ChatOnDevice, modifier: Modifier = Modifier, line: AnnotatedString = AnnotatedString(row.line), plain: Boolean = false, start: Dp = T.Space.md,
    menu: (() -> Unit)? = null, draft: Boolean = false, runs: Boolean = false, matches: Int? = null, fold: SubchatFold? = null, toggleFold: () -> Unit = {}, onClick: () -> Unit,
) {
    // Large text needs the room; nothing is cut then.
    val lines = if (LocalDensity.current.fontScale > 1.3f) 3 else 1
    val away = !row.isLive
    // A parent whose device is away still shows for its subchats elsewhere.
    val folded = fold?.takeIf { it.closed }?.status
    val dot = folded?.kind?.dot ?: row.chat.dot
    val dim = away && folded == null
    val needs = dot == DotState.NeedsYou && !dim && !plain
    val radius = T.Radius.lg
    val quiet = if (needs) T.Color.Text.onNeedsYou() else T.Color.Text.secondary()
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(radius)).then(if (needs) Modifier.needsYouRow(radius) else Modifier)
            .combinedClickable(role = Role.Button, onLongClickLabel = if (menu == null) null else "Chat menu", onLongClick = menu, onClick = onClick)
            .heightIn(min = T.Layout.rowHeightTouch).padding(start = start, end = if (fold == null) T.Space.md else 0.dp, top = T.Space.sm, bottom = T.Space.sm),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        ChatGlyph(AitvarasGlyph.of(row.chat.glyph).drawable, if (plain) DotState.Seen else dot, dim = dim)
        Column(Modifier.weight(1f)) {
            Text(
                row.chat.title, color = T.Color.Text.primary(), maxLines = lines, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Row.style(if (row.chat.unseen && !plain) T.FontWeight.semibold else T.FontWeight.medium),
            )
            // What a tooltip says on the Mac.
            Text(folded?.let { AnnotatedString(it.text) } ?: line, color = quiet, maxLines = lines, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
        }
        if (runs) Symbol(R.drawable.sym_terminal, label = "Command running", tint = quiet, size = T.Icon.frameSm)
        if (draft) Symbol(R.drawable.sym_edit, label = "Unsent draft", tint = quiet, size = MARK)
        if (row.chat.mode == ChatMode.FULL_ACCESS && !row.copy) {
            val time = DateFormat.getTimeFormat(LocalContext.current)
            Symbol(R.drawable.sym_gpp_maybe, label = row.chat.fullAccess { time.format(Date(it)) }, tint = T.Color.Risk.text(), size = MARK)
        }
        if (row.chat.restricted) Symbol(R.drawable.sym_lock, Modifier.semantics { contentDescription = RestrictedChat.LABEL }, tint = quiet, size = MARK)
        // The line below the title says what these two mark.
        if (row.isLive && row.chat.state == ChatState.MOVING) Symbol(R.drawable.sym_swap_horiz, tint = quiet, size = MARK)
        if (row.copy) Symbol(R.drawable.sym_content_copy, tint = T.Color.Text.secondary(), size = MARK)
        if (row.chat.keepAwake && !row.copy) Symbol(R.drawable.sym_coffee, label = "Keeps ${row.deviceName} awake until the chat continues", tint = quiet, size = MARK)
        if (matches != null) Text(
            "$matches", Modifier.background(T.Color.Fill.secondary(), CircleShape).padding(horizontal = T.Space.s)
                .clearAndSetSemantics { contentDescription = if (matches == 1) "1 matching message" else "$matches matching messages" },
            color = T.Color.Text.secondary(), style = TypeRole.Caption.style(T.FontWeight.semibold),
        )
        Text(shortAge(row.chat.updatedMs), color = quiet, style = TypeRole.Footnote.style())
        if (fold != null) FoldButton(fold.closed, if (fold.closed) "${fold.count}" else null, "Subchats of ${row.chat.title}", quiet, toggleFold)
    }
}

/** "Full access until 14:30". */
internal fun ChatSummary.fullAccess(time: (Long) -> String): String =
    fullAccessEndsMs?.takeIf { !fullAccessOpen }?.let { "Full access until ${time(it.toLong())}" } ?: "Full access, no time limit"

/** A chevron that opens what stands below it; closed, with how much that is. */
@Composable
internal fun FoldButton(closed: Boolean, count: String?, label: String, tint: Color, toggle: () -> Unit) {
    val turn by animateFloatAsState(if (closed) 0f else 90f, Motion.snappy(), label = "chevron")
    Row(
        Modifier.clip(CircleShape).clickable(role = Role.Button, onClick = toggle).sizeIn(minWidth = T.Control.touch, minHeight = T.Control.touch).semantics(mergeDescendants = true) {
            contentDescription = label
            stateDescription = if (closed) "Folded" else "Open"
        },
        horizontalArrangement = Arrangement.spacedBy(T.Space.xxs, Alignment.CenterHorizontally), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (count != null) Text(count, color = tint, style = TypeRole.Footnote.style().steady())
        Symbol(R.drawable.sym_chevron_right, Modifier.rotate(turn), tint = tint, size = T.Icon.frameSm)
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
        for (ask in session.accessAsks) add(Notice("ask ${ask.device.id} ${ask.row.device}", R.drawable.sym_devices, "${ask.row.name} wants to use ${ask.device.row.name}", "Review") {
            session.settingsPage = null
            session.show(Place.Settings)
        })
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
internal fun PairedDevice.trouble(copies: Boolean) = when (row.link) {
    DeviceLink.OFFLINE -> (if (row.syncsThrough == null) "${row.name} is offline" else "Can't reach ${row.name}").takeIf { copies || chats.rows.isNotEmpty() || row.hasScreen == false }
    DeviceLink.UPDATE_NEEDED -> awayWords
    DeviceLink.ONLINE -> row.unreadNotice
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
