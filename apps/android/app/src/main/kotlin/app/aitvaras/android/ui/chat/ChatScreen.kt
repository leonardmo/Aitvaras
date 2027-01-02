package app.aitvaras.android.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.PictureKey
import app.aitvaras.android.session.PictureOffer
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Placed
import app.aitvaras.android.session.ReviewWords
import app.aitvaras.android.session.RunOffer
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SuggestedCommand
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.session.cardCount
import app.aitvaras.android.session.explain
import app.aitvaras.android.ui.ChatGlyph
import app.aitvaras.android.ui.Chip
import app.aitvaras.android.ui.Dock
import app.aitvaras.android.ui.DockRoom
import app.aitvaras.android.ui.GlassAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.Surfaces
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chats.ChatMenu
import app.aitvaras.android.ui.chats.RenameChat
import app.aitvaras.android.ui.chats.marked
import app.aitvaras.android.ui.chats.whereabouts
import app.aitvaras.android.ui.dot
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.fadedEnd
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.memory.MemorySheet
import app.aitvaras.android.ui.runningFlow
import app.aitvaras.android.ui.surface
import app.aitvaras.android.ui.systemTop
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.ExplainTarget
import uniffi.aitvaras_viewmodels.ImageSource
import uniffi.aitvaras_viewmodels.MemoryRow
import uniffi.aitvaras_viewmodels.MemoryUndoView
import uniffi.aitvaras_viewmodels.QuestionAnswer
import uniffi.aitvaras_viewmodels.TurnAction

/** One chat: the transcript over the whole screen, its header and the dock floating above it (android.md, "Chat"). */
@Composable
fun ChatScreen(session: Session, chat: OpenChat) {
    val summary = chat.summary
    // What the user reads isn't news any more, also when it arrives while they look.
    LaunchedEffect(chat, summary?.unseen) {
        if (summary?.unseen == true) chat.device?.let { session.act(quiet = true) { it.core.markChatSeen(chat.id) } }
    }
    val actions = remember(chat) { Actions(session, chat.id, chat.device) }
    val dock = LocalDock.current
    // Before they are laid out for the first time: what they usually take.
    val density = LocalDensity.current
    val usual = systemTop + 68.dp
    var header by remember { mutableIntStateOf(with(density) { usual.roundToPx() }) }
    var cards by remember { mutableIntStateOf(0) }
    Box(Modifier.fillMaxSize()) {
        val room = { dock.room + cards }
        Rows(
            chat.transcript, chat.jump, chat::inputs, actions, room,
            DockRoom(room, density, with(density) { header.toDp() } + 10.dp - GAP / 2, 20.dp, 42.dp - GAP / 2),
            cardsBelow = chat.device?.let { countedBelow(it, chat.id, chat.transcript, chat.subchats.rows).size } ?: 0,
            below = if (chat.device == null) null else below(session, chat),
        )
        if (!chat.transcript.hasLoaded) key(chat) { LoadingChat(chat.device?.loading(chat.id) ?: "Opening the chat…", chat.device?.let { it.isCurrent && chat.id !in it.row.unreadChats || it.row.link == DeviceLink.CONNECTING } != false, Modifier.align(Alignment.Center)) }
        chat.device?.let { device ->
            Box(
                Modifier.align(Alignment.BottomCenter).offset { IntOffset(0, -dock.room - T.Space.sm.roundToPx()) }.onSizeChanged { cards = it.height }
                    .cardRoom { header + dock.room + T.Space.sm.roundToPx() },
            ) { DecisionCards(session, device, chat.id, chat.transcript, chat.subchats.rows) }
        }
        // While the chat slides away, the page under it has it.
        if (session.chat === chat) WaitingOver(session) { header }
        Header(session, chat, Modifier.onSizeChanged { header = it.height })
    }
    actions.editing?.let { MemorySheet(session, it) { actions.editing = null } }
}

/** Its live state, not the draft's: typing redraws only what shows it. */
private fun below(session: Session, chat: OpenChat): BelowAnswer? {
    val live = chat.transcript.live ?: return null
    val turn = { action: TurnAction -> chat.device?.core?.let { core -> session.act { core.turnAction(chat.id, action) } } }
    return BelowAnswer(
        if (chat.summary?.archived == true) emptyList() else live.suggestions, live.review,
        { chat.draft }, { chat.attachments.items.size }, { chat.sending }, chat.written::take,
    ) { action ->
        when (action) {
            ReviewWords.Action.Open -> live.review?.chat?.let(session::openChat)
            ReviewWords.Action.Dismiss -> turn(TurnAction.DismissReview)
            ReviewWords.Action.Fix -> turn(TurnAction.FixReview)
            ReviewWords.Action.Again -> turn(TurnAction.StartReview)
        }
    }.takeUnless { it.isEmpty }
}

/** The first rows come from the chat's device, which takes seconds over a slow connection. Most are there at once, so it says so only after a moment. */
@Composable
internal fun LoadingChat(text: String, comes: Boolean, modifier: Modifier = Modifier) {
    var slow by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(SLOW_MS)
        slow = true
    }
    if (!slow) return
    Column(
        modifier.fillMaxWidth(0.7f).semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(T.Space.md),
    ) {
        Text(
            text, color = T.Color.Text.secondary(), style = TypeRole.Body.style(), textAlign = TextAlign.Center,
        )
        if (comes) Box(Modifier.fillMaxWidth(0.6f).height(T.Space.xs).clip(CircleShape).background(T.Color.Fill.pressed()).runningFlow())
    }
}

private const val SLOW_MS = 500L

/** What a chat there that hasn't loaded yet waits for. */
internal fun PairedDevice.loading(chat: String): String =
    when {
        isCurrent && chat in row.unreadChats -> "Update this phone to see this chat."
        isCurrent -> "Getting the chat from ${row.name}…"
        row.link == DeviceLink.OFFLINE -> "${row.name} can't be reached now. The chat comes when it's back."
        row.link == DeviceLink.CONNECTING -> awayWords
        else -> "$awayWords."
    }

/**
 * At most half the screen, and never more than what the header, the composer
 * and the keyboard leave ([taken]): what a card asks for must be readable
 * wherever its buttons are.
 */
internal fun Modifier.cardRoom(taken: Density.() -> Int) = layout { measurable, constraints ->
    val room = minOf(constraints.maxHeight / 2, constraints.maxHeight - taken()).coerceAtLeast(0)
    val placed = measurable.measure(constraints.copy(minHeight = 0, maxHeight = room))
    layout(placed.width, placed.height) { placed.place(0, 0) }
}

/** No line or bar: the transcript fades out beneath it. A tap on the name renames the chat, one on the glyph opens its menu. */
@Composable
private fun Header(session: Session, chat: OpenChat, modifier: Modifier) {
    val summary = chat.summary
    val device = chat.device
    var menu by remember { mutableStateOf(false) }
    var renaming by remember(chat) { mutableStateOf(false) }
    // Nothing in a copy can be changed.
    val can = summary != null && device != null
    val ground = T.Color.Surface.content()
    // Where the text is very large, the name counts more than the place.
    val large = LocalDensity.current.fontScale > 1.5f
    Column(
        modifier.fillMaxWidth().background(Brush.verticalGradient(0f to ground, 0.62f to ground, 1f to ground.copy(alpha = 0f)))
            .padding(start = Dock.edge - 2.dp, end = Dock.edge - 2.dp, top = systemTop + T.Space.xs, bottom = T.Space.lg),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            GlassAction(R.drawable.sym_chevron_left, "Back", null) { session.closeChat() }
            ChatName(
                summary, listOfNotNull(summary?.doing.takeIf { device != null }, if (summary == null || large) null else session.whereabouts(summary, device?.row?.name ?: session.copy(chat.id)?.ownerName ?: "Another device")).joinToString(", ").ifEmpty { null },
                openMenu = { menu = true }.takeIf { can }, rename = { renaming = true }.takeIf { can && summary?.state != ChatState.MOVING },
            )
            val project = summary?.let { chat -> session.projects.rows.firstOrNull { it.id == chat.projectId } }
            if (project != null) GlassAction(R.drawable.sym_settings, "Settings of ${project.name}", null) { session.projectActions.open(project.id, chat) }
            GlassAction(R.drawable.sym_search, "Find in chat", null) { if (chat.finds) chat.endFind() else chat.find() }
        }
        Column(Modifier.padding(start = (T.Control.touch + T.Space.sm) * 2)) {
            if (summary?.restricted == true) RestrictedChip(summary, Modifier.padding(top = T.Space.xs), device?.let { { session.act { it.core.liftRestriction(chat.id) } } })
            if (summary?.sandboxed == false) UnsandboxedChip(Modifier.padding(top = T.Space.xs))
            if (session.hasChanges(chat)) {
                val worktree = summary?.worktree
                val gone = worktree?.gone == true
                Chip(
                    if (gone) "Worktree is gone" else worktree?.branch ?: "Changes", Modifier.semantics { onClick("Show changes", null) },
                    R.drawable.sym_fork_right, risky = gone, height = HEADER_CHIP,
                ) { session.openChanges(chat) }
            }
            val commands = with(session) { chat.commands }
            commands?.running(chat.id)?.let { running -> Chip("Command running", symbol = R.drawable.sym_terminal, height = HEADER_CHIP) { commands.open(running) } }
            LinkedChats(session, chat)
        }
    }
    if (menu && summary != null && device != null) ChatMenu(session, device, summary) { menu = false }
    if (renaming && summary != null && device != null) RenameChat(session, device, summary) { renaming = false }
}

/** What its turn does, in the panel's words: the panel may be out of sight. */
internal val ChatSummary.doing: String?
    get() = when (state) {
        ChatState.RUNNING -> if (stuck == null) "Working" else "Not responding"
        ChatState.NEEDS_YOU -> "Waiting for you"
        else -> null
    }

/** The glyph opens the chat's menu, the title renames the chat, and the pencil says so. Neither in a copy. */
@Composable
internal fun RowScope.ChatName(summary: ChatSummary?, place: String?, openMenu: (() -> Unit)?, rename: (() -> Unit)?) {
    if (summary != null) Box(
        Modifier.size(T.Control.touch).clip(CircleShape).then(
            if (openMenu == null) Modifier else Modifier.clickable(role = Role.Button, onClick = openMenu).semantics { contentDescription = "Chat menu" },
        ),
        contentAlignment = Alignment.Center,
    ) { ChatGlyph(AitvarasGlyph.of(summary.glyph).drawable, summary.dot, ring = T.Color.Surface.content()) }
    Column(
        Modifier.weight(1f).clip(RoundedCornerShape(T.Radius.lg)).then(
            if (openMenu == null) Modifier
            else Modifier.combinedClickable(
                onClickLabel = "Rename chat".takeIf { rename != null }, role = Role.Button, onLongClickLabel = "Chat menu", onLongClick = openMenu, onClick = rename ?: openMenu,
            ),
        ).heightIn(min = T.Control.touch),
        verticalArrangement = Arrangement.Center,
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(T.Space.s), verticalAlignment = Alignment.CenterVertically) {
            Text(
                summary?.title ?: "Chat", Modifier.weight(1f, fill = false).semantics { heading() }, color = T.Color.Text.primary(),
                maxLines = if (LocalDensity.current.fontScale > 1.5f) 2 else 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style(T.FontWeight.semibold),
            )
            if (rename != null) Symbol(R.drawable.sym_edit, tint = T.Color.Text.secondary(), size = 16.dp)
        }
        if (place != null) Text(place, color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
    }
}

/** Full access in a chat the user started runs without Aitvaras's sandbox; the header always says so (D31). */
@Composable
internal fun UnsandboxedChip(modifier: Modifier = Modifier) = Chip("Outside the sandbox", modifier, R.drawable.sym_gpp_maybe, risky = true, height = HEADER_CHIP)

/** A chip under the chat's name. */
internal val HEADER_CHIP = 28.dp

/** The parent of a subchat, the chat this one continues, and the ones that continue it. Tap opens them, when this phone has them. */
@Composable
private fun LinkedChats(session: Session, chat: OpenChat) {
    val summary = chat.summary ?: return
    val links = listOfNotNull(summary.continuedFrom?.let { it to true }) + summary.continuedAs.map { it to false }
    val all = session.allChats
    summary.parent?.let { id -> all.firstOrNull { it.chat.id == id } }?.let { parent ->
        LineButton("in ${parent.chat.title}", Modifier.offset(x = -T.Space.sm)) { session.open(parent) }
    }
    for ((link, from) in links) {
        // Without a device it is on the one that has this chat.
        val target = all.firstOrNull { it.chat.id == link.chat && (link.device == null || it.device == link.device) } ?: all.firstOrNull { it.chat.id == link.chat }
        if (target != null) LineButton("${if (from) "Continued from" else "Continued as"} ${target.chat.title}", Modifier.offset(x = -T.Space.sm)) { session.open(target) }
        else Text(if (from) "Continued from another chat" else "Continued in another chat", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    }
}

/**
 * The transcript, newest at the bottom. It follows the end until the user
 * scrolls away. Another chat in its place, or the same one from elsewhere,
 * starts anew.
 */
@Composable
internal fun Rows(
    transcript: Transcript, jump: OpenChat.Jump?, inputs: (String) -> CardInputs, actions: RowActions, room: () -> Int = { 0 },
    padding: PaddingValues = PaddingValues(20.dp), cardsBelow: Int = 0, below: BelowAnswer? = null,
) = key(transcript) { TranscriptList(transcript, jump, inputs, actions, room, padding, cardsBelow, below) }

/** Between two rows; quiet lines stand closer. */
private val GAP = T.Space.lg

@Composable
private fun TranscriptList(
    transcript: Transcript, jump: OpenChat.Jump?, inputs: (String) -> CardInputs, actions: RowActions, room: () -> Int, padding: PaddingValues, cardsBelow: Int,
    below: BelowAnswer?,
) {
    val list = rememberLazyListState()
    var follows by remember { mutableStateOf(true) }
    val rows = transcript.entries.asReversed()
    val waiting = transcript.waiting

    // Only the user's own scrolling decides whether to follow.
    LaunchedEffect(list) {
        snapshotFlow { list.isScrollInProgress to list.atEnd }.collect { (scrolls, atEnd) ->
            if (!scrolls) return@collect
            val back = atEnd && transcript.newer == 0L
            // The rows around the place the user came from would stop growing at some point.
            if (back && !follows) transcript.toEnd()
            follows = back
        }
    }
    // Only the chat's end has them.
    val ends = transcript.newer == 0L

    /** Items below the newest row. */
    fun beneath() = (if (transcript.streaming != null && ends) 1 else 0) + if (below != null && ends) 1 else 0
    LaunchedEffect(rows, transcript.streaming, follows, below?.suggestions, below?.review) {
        if (follows && !list.isScrollInProgress) list.scrollToItem(0)
    }
    // It shows also where its turn's details are closed.
    val match = remember(rows, jump) { rows.indexOfFirst { it is Placed.Row && it.seq == jump?.seq } }
    LaunchedEffect(jump, match >= 0) {
        if (match < 0) return@LaunchedEffect
        follows = false
        list.scrollToItem(match + beneath())
    }
    val scope = rememberCoroutineScope()

    /** Opened from the box below a long answer, all of them can be out of sight: then the first one goes to the top. */
    suspend fun showDetails(turn: ULong) {
        // The next frame has the rows that opened.
        withFrameNanos { }
        val details = transcript.workOf(turn)
        val shown = list.layoutInfo.visibleItemsInfo
        if (details.isEmpty() || shown.any { it.key in details }) return
        follows = false
        val index = transcript.entries.asReversed().indexOfFirst { it.key == details.first() } + beneath()
        list.scrollToItem(index)
        // The list counts from its end, so the row is at the bottom now.
        val height = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }?.size ?: return
        val room = with(list.layoutInfo) { viewportSize.height - beforeContentPadding - afterContentPadding }
        if (height < room) list.scrollToItem(index, height - room)
    }
    LoadsMore(list, transcript, follows)
    FillsScreen(list, transcript, follows, below != null)

    if (transcript.hasLoaded && rows.isEmpty() && transcript.streaming == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Text("Nothing here yet.", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
        }
    }
    val header = with(LocalDensity.current) { (padding.calculateTopPadding() + GAP / 2).toPx() }

    /** An activity panel fills the room below, then opens upwards until its head would leave the screen: from there it goes down. */
    fun grew(by: Float, top: Float) {
        val up = by - list.roomLeft
        val beyond = header - (top - up)
        if (up <= 0 || beyond <= 0) return
        list.dispatchRawDelta(minOf(up, beyond))
        follows = false
    }
    LazyColumn(
        Modifier.fillMaxSize().fadedEnd(room), list, contentPadding = padding, reverseLayout = true,
        verticalArrangement = Arrangement.Top,
    ) {
        if (below != null && ends) item(key = "below") { Box(Modifier.padding(vertical = T.Space.xs)) { BelowAnswerView(below) } }
        val streaming = transcript.streaming
        if (streaming != null && transcript.newer == 0L) {
            item(key = "streaming") {
                Box(Modifier.padding(vertical = GAP / 2)) { MarkdownView(streaming.committed + streaming.tail, T.Color.Text.primary()) }
            }
        }
        items(rows, key = { it.key }, contentType = { it::class }) { entry ->
            when (entry) {
                is Placed.Row -> {
                    val found = entry.seq == jump?.seq
                    val marked = if (found) Modifier.clip(RoundedCornerShape(T.Radius.sm)).background(T.Color.Surface.selection()) else Modifier
                    val index = waiting.indexOf(entry.seq)
                    CompositionLocalProvider(LocalCardCount provides if (index < 0) null else cardCount(index, waiting.size + cardsBelow)) {
                        Box(Modifier.padding(vertical = if (entry.isLine) T.Space.xxs else GAP / 2).then(marked).fillMaxWidth()) { TranscriptRowView(entry.row, inputs, actions, found) }
                    }
                }
                is Placed.Panel -> {
                    val top = remember { floatArrayOf(0f) }
                    Box(Modifier.padding(vertical = GAP / 2)) {
                        TurnPanel(
                            entry.activity, Modifier.onGloballyPositioned { top[0] = it.positionInRoot().y }, memory = actions.panels, detailsOpen = entry.detailsOpen,
                            toggleDetails = {
                                transcript.toggleDetails(entry.turn)
                                scope.launch { showDetails(entry.turn) }
                            }, stop = actions.stopAndContinue,
                            review = transcript.live?.reviewOffer?.takeIf { entry.turn == transcript.lastTurn }
                                ?.let { offer -> actions.startReview?.let { ReviewStart(offer.blocked, it) } },
                        ) { grew(it, top[0]) }
                    }
                }
            }
        }
    }
    val away by remember(list, transcript) { derivedStateOf { !list.atEnd || transcript.newer > 0 } }
    if (!follows && away) {
        Box(Modifier.fillMaxSize().offset { IntOffset(0, -room() - T.Space.xs.roundToPx()) }, contentAlignment = Alignment.BottomCenter) {
            val jumpTo = {
                transcript.toEnd()
                follows = true
            }
            Row(
                Modifier.clip(CircleShape).surface(Surfaces.floating().copy(fill = T.Color.Surface.card()), 24.dp).clickable(role = Role.Button, onClick = jumpTo).heightIn(min = T.Control.touch)
                    .padding(horizontal = T.Space.lg),
                horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
            ) {
                Symbol(R.drawable.sym_arrow_downward, size = 18.dp)
                Text(if (transcript.newer > 0) "Jump to latest (${transcript.newer} new)" else "Jump to latest", color = T.Color.Text.primary(), style = TypeRole.Footnote.style(T.FontWeight.semibold))
            }
        }
    }
}

/** The free space below a chat that doesn't fill the screen. */
private val LazyListState.roomLeft get() = with(layoutInfo) {
    val newest = visibleItemsInfo.firstOrNull()
    val oldest = visibleItemsInfo.lastOrNull()
    if (newest == null || oldest == null || newest.index != 0 || oldest.index != totalItemsCount - 1) 0
    else (viewportSize.height - beforeContentPadding - afterContentPadding - (oldest.offset + oldest.size - newest.offset)).coerceAtLeast(0)
}

private val LazyListState.atEnd get() = firstVisibleItemIndex == 0 && firstVisibleItemScrollOffset < 40

/** Asks for the rows around the user's place when they come near an edge of what is loaded. */
@Composable
private fun LoadsMore(list: LazyListState, transcript: Transcript, follows: Boolean) {
    val seqs by remember(transcript) { derivedStateOf { transcript.entries.associate { it.key to it.seq } } }
    LaunchedEffect(list, follows) {
        if (follows) return@LaunchedEffect
        snapshotFlow {
            val shown = list.layoutInfo.visibleItemsInfo.mapNotNull { seqs[it.key] }
            // Also looked at again when more rows came, for a long folded turn.
            listOf(shown.minOrNull(), shown.maxOrNull(), transcript.rows.firstOrNull()?.seq, transcript.rows.lastOrNull()?.seq)
        }.collect { (oldest, newest) -> if (oldest != null && newest != null) transcript.scrolled(oldest, newest) }
    }
}

/**
 * Rows of a folded turn take no room, so the newest rows may not fill the
 * screen, and then nobody could scroll to the ones before.
 */
@Composable
private fun FillsScreen(list: LazyListState, transcript: Transcript, follows: Boolean, below: Boolean) {
    LaunchedEffect(list, transcript, follows, below) {
        if (!follows) return@LaunchedEffect
        snapshotFlow {
            val layout = list.layoutInfo
            val fits = layout.visibleItemsInfo.lastOrNull()?.index == layout.totalItemsCount - 1
            // A layout of other rows than these says nothing about them.
            val drawn = fits && layout.totalItemsCount == transcript.entries.size + (if (transcript.streaming != null) 1 else 0) + if (below && transcript.newer == 0L) 1 else 0
            drawn to transcript.rows.size
        }.collect { (drawn, _) -> if (drawn) transcript.fill() }
    }
}

/** For the rows of one chat, also where its cards show in its parent. */
internal class Actions(private val session: Session, private val chat: String, private val device: PairedDevice?) : RowActions {
    override val panels = session.panelMemory(chat)

    /** Nothing in a copy can be answered. */
    private fun ask(work: suspend (RemoteCore) -> Unit) {
        val core = device?.core ?: return
        session.act { work(core) }
    }

    override fun approve(card: String, forProject: Boolean) = ask { it.approve(card, forProject) }
    override fun deny(card: String) = ask { it.deny(card, null) }
    override fun answerPlan(request: String, approve: Boolean) = ask { it.answerPlan(chat, request, approve, null) }
    override fun answerQuestions(request: String, answers: List<QuestionAnswer>) = ask { it.answerQuestions(chat, request, answers) }
    override fun cancelMessage(id: String) = ask { it.cancelMessage(chat, id) }

    // Memories are synced, so this phone takes the change back itself.
    override fun undoMemory(change: MemoryUndoView) = session.act { session.core.undoMemoryChange(change.memoryId, change.changeId) }
    override val openChat: (String) -> Unit = session::openChat
    override fun openMemory() = session.show(Place.Memory)

    // The phone has the memories too, so it changes them itself.
    var editing by mutableStateOf<MemoryRow?>(null)
    override fun forgetMemory(memory: MemoryRow) = session.act { session.core.trashMemory(memory.id) }
    override fun editMemory(memory: MemoryRow) {
        editing = memory
    }

    override val allowProposalAgain: ((String, UInt) -> Unit)?
        get() = if (device == null) null else { id, revision -> ask { it.allowProposalAgain(id, revision) } }
    override val stopAndContinue: (() -> Unit)?
        get() = if (device == null) null else ({ ask { it.turnAction(chat, TurnAction.StopAndContinue) } })
    override val startReview = if (device == null) null else ({ ask { it.turnAction(chat, TurnAction.StartReview) } })

    override val filesStayOn get() = if (device == null) session.copy(chat)?.ownerName?.ifEmpty { null } ?: "another device" else null

    override fun explainCard(card: String) = session.explain(device, chat, ExplainTarget.Card(card))
    override fun explainRow(seq: ULong) = session.explain(device, chat, ExplainTarget.Row(chat, seq))

    override fun offer(seq: ULong, command: String) = device?.let { RunOffer(it.commands, SuggestedCommand(chat, seq, command)) }

    override fun picture(seq: ULong, source: ImageSource.Elsewhere) = device?.let { on ->
        PictureOffer(
            on.pictures, PictureKey(chat, seq, source), { asked -> on.core.openPicture(chat, seq, source.reference, source.version, asked) },
        ) { path ->
            // The core names the copy, always like a picture.
            val name = path.substringAfterLast('/')
            session.act { session.fileActions.show(path, name, FROM_CHAT) }
        }
    }

    override fun openFile(seq: ULong, file: AttachmentView) = ask {
        val path = it.openAttachment(chat, seq, file.id)
        session.fileActions.show(path, file.name, FROM_CHAT, file.mediaType)
    }
}

private const val FROM_CHAT = "From a chat"

val ChatState.runs get() = this == ChatState.RUNNING || this == ChatState.NEEDS_YOU
