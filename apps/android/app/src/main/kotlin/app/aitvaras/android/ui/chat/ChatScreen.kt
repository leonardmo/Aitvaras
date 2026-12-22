package app.aitvaras.android.ui.chat

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.session.isShown
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.SearchField
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chats.SearchOptions
import app.aitvaras.android.ui.drawable
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.MemoryUndoView
import uniffi.aitvaras_viewmodels.QuestionAnswer

@Composable
fun ChatScreen(session: Session, chat: OpenChat) {
    BackHandler { if (chat.finds) chat.endFind() else session.closeChat() }
    val summary = chat.summary
    // What the user reads isn't news any more, also when it arrives while they look.
    LaunchedEffect(chat, summary?.unseen) {
        if (summary?.unseen == true) chat.device?.let { session.act { it.core.markChatSeen(chat.id) } }
    }
    val actions = remember(chat) { Actions(session, chat) }
    BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
    val half = maxHeight * 0.5f
    Column(Modifier.fillMaxSize()) {
        Header(session, chat)
        LinkedChats(session, chat)
        if (chat.finds) FindBar(chat)
        HorizontalDivider(color = T.Color.Line.separator())
        Box(Modifier.weight(1f)) { Rows(chat.transcript, chat.jump, chat::inputs, actions) }
        chat.device?.let { DecisionCards(session, it, chat.id, chat.transcript, half) }
        Composer(session, chat)
    }
    }
}

@Composable
private fun Header(session: Session, chat: OpenChat) {
    val summary = chat.summary
    Row(Modifier.fillMaxWidth().padding(end = T.Space.lg), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        IconAction(R.drawable.sym_arrow_back, "Back") { session.closeChat() }
        if (summary != null) {
            Box {
                Symbol(AitvarasGlyph.of(summary.glyph).drawable)
                StateDot(summary.state, Modifier.align(Alignment.BottomEnd))
            }
        }
        Column(Modifier.weight(1f)) {
            Text(
                summary?.title ?: "Chat", color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Body.style(T.FontWeight.semibold),
            )
            Text(
                listOfNotNull(summary?.agentTitle, chat.device?.row?.name ?: session.copy(chat.id)?.ownerName).joinToString(" · "), color = T.Color.Text.secondary(),
                maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(),
            )
            if (summary?.sandboxed == false) UnsandboxedChip()
        }
        IconAction(R.drawable.sym_search, "Find in chat") { if (chat.finds) chat.endFind() else chat.find() }
    }
}

/** Full access in a chat the user started runs without Aitvaras's sandbox; the header always says so (D31). */
@Composable
internal fun UnsandboxedChip() = Row(
    Modifier.padding(top = T.Space.xxs).clip(RoundedCornerShape(T.Radius.full)).background(T.Color.Risk.fill()).padding(horizontal = T.Space.sm, vertical = T.Space.xxs),
    horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
) {
    Symbol(R.drawable.sym_gpp_maybe, tint = T.Color.Risk.text(), size = T.Icon.frameSm)
    Text("Outside the sandbox", color = T.Color.Risk.text(), style = TypeRole.Caption.style(T.FontWeight.medium))
}

/** The chat this one continues, and the ones that continue it. Tap opens them, when this phone has them. */
@Composable
private fun LinkedChats(session: Session, chat: OpenChat) {
    val summary = chat.summary ?: return
    val links = listOfNotNull(summary.continuedFrom?.let { it to true }) + summary.continuedAs.map { it to false }
    if (links.isEmpty()) return
    val all = session.allChats
    Column(Modifier.fillMaxWidth().padding(horizontal = T.Space.sm)) {
        for ((link, from) in links) {
            // Without a device it is on the one that has this chat.
            val target = all.firstOrNull { it.chat.id == link.chat && (link.device == null || it.device == link.device) } ?: all.firstOrNull { it.chat.id == link.chat }
            if (target != null) LineButton("${if (from) "Continued from" else "Continued as"} ${target.chat.title}") { session.open(target) }
            else Text(
                if (from) "Continued from another chat" else "Continued in another chat", Modifier.padding(horizontal = T.Space.sm), color = T.Color.Text.secondary(),
                style = TypeRole.Footnote.style(),
            )
        }
    }
}

/** Find in this chat: also in what isn't loaded. The text around the match shows here, as it can be inside a folded panel. */
@Composable
private fun FindBar(chat: OpenChat) {
    val finder = chat.finder
    val focus = remember { FocusRequester() }
    LaunchedEffect(chat) { if (finder.query.isEmpty()) focus.requestFocus() }
    Column(Modifier.fillMaxWidth().padding(bottom = T.Space.sm)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f).focusRequester(focus)) { SearchField(finder.query, "Find in chat") { finder.ask(it) } }
            SearchOptions(finder)
        }
        if (finder.active) Row(Modifier.padding(start = T.Space.xl, end = T.Space.xs), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(
                    finder.problem ?: if (finder.searching && finder.rows.isEmpty()) "Searching…" else finder.position,
                    color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(T.FontWeight.medium),
                )
                if (finder.excerpt.isNotEmpty()) Text(
                    finder.excerpt, color = T.Color.Text.secondary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(),
                )
            }
            if (finder.rows.isNotEmpty()) {
                IconAction(R.drawable.sym_expand_less, "Previous match") { finder.step(back = true) }
                IconAction(R.drawable.sym_expand_more, "Next match") { finder.step(back = false) }
            }
        }
        HorizontalDivider(Modifier.padding(top = T.Space.xs), color = T.Color.Line.separator())
    }
}

/**
 * The transcript, newest at the bottom. It follows the end until the user
 * scrolls away. Another chat in its place, or the same one from elsewhere,
 * starts anew.
 */
@Composable
internal fun Rows(transcript: Transcript, jump: OpenChat.Jump?, inputs: (String) -> CardInputs, actions: RowActions) =
    key(transcript) { TranscriptList(transcript, jump, inputs, actions) }

@Composable
private fun TranscriptList(transcript: Transcript, jump: OpenChat.Jump?, inputs: (String) -> CardInputs, actions: RowActions) {
    val list = rememberLazyListState()
    var follows by remember { mutableStateOf(true) }
    val rows = remember(transcript.rows) { transcript.rows.filter { it.isShown }.asReversed() }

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
    LaunchedEffect(rows, transcript.streaming, follows) {
        if (follows && !list.isScrollInProgress) list.scrollToItem(0)
    }
    // A match in a folded panel shows at the row the panel hangs on, the nearest one before it.
    val match = remember(rows, jump) { jump?.let { rows.firstOrNull { row -> row.seq <= jump.seq } }?.takeIf { transcript.rows.any { it.seq == jump.seq } } }
    LaunchedEffect(jump, match?.seq) {
        if (match == null) return@LaunchedEffect
        follows = false
        val above = if (transcript.streaming != null && transcript.newer == 0L) 1 else 0
        list.scrollToItem(rows.indexOf(match) + above)
    }
    LoadsMore(list, transcript, follows)
    FillsScreen(list, transcript, follows)

    if (transcript.hasLoaded && rows.isEmpty() && transcript.streaming == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Text("Nothing here yet.", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
        }
    }
    LazyColumn(
        Modifier.fillMaxSize(), list, contentPadding = PaddingValues(T.Space.lg), reverseLayout = true,
        verticalArrangement = Arrangement.spacedBy(T.Space.md, Alignment.Top),
    ) {
        val streaming = transcript.streaming
        if (streaming != null && transcript.newer == 0L) {
            item(key = "streaming") {
                MarkdownView(streaming.committed + streaming.tail, T.Color.Text.primary())
            }
        }
        items(rows, key = { it.seq.toLong() }) { row ->
            val marked = if (row.seq == match?.seq) Modifier.clip(RoundedCornerShape(T.Radius.sm)).background(T.Color.Surface.selection()) else Modifier
            Box(marked.fillMaxWidth()) { TranscriptRowView(row, inputs, actions) }
        }
    }
    val away by remember(list, transcript) { derivedStateOf { !list.atEnd || transcript.newer > 0 } }
    if (!follows && away) {
        Box(Modifier.fillMaxSize().padding(T.Space.md), contentAlignment = Alignment.BottomCenter) {
            AitvarasButton("Jump to latest") {
                transcript.toEnd()
                follows = true
            }
        }
    }
}

private val LazyListState.atEnd get() = firstVisibleItemIndex == 0 && firstVisibleItemScrollOffset < 40

/** Asks for the rows around the user's place when they come near an edge of what is loaded. */
@Composable
private fun LoadsMore(list: LazyListState, transcript: Transcript, follows: Boolean) {
    LaunchedEffect(list, follows) {
        if (follows) return@LaunchedEffect
        snapshotFlow {
            val shown = list.layoutInfo.visibleItemsInfo.mapNotNull { (it.key as? Long)?.toULong() }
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
private fun FillsScreen(list: LazyListState, transcript: Transcript, follows: Boolean) {
    LaunchedEffect(list, transcript, follows) {
        if (!follows) return@LaunchedEffect
        snapshotFlow {
            val layout = list.layoutInfo
            val fits = layout.visibleItemsInfo.lastOrNull()?.index == layout.totalItemsCount - 1
            // A layout of other rows than these says nothing about them.
            val drawn = fits && layout.totalItemsCount == transcript.rows.count { it.isShown } + if (transcript.streaming != null) 1 else 0
            drawn to transcript.rows.size
        }.collect { (drawn, _) -> if (drawn) transcript.fill() }
    }
}

private class Actions(private val session: Session, private val chat: OpenChat) : RowActions {
    /** Nothing in a copy can be answered. */
    private fun ask(work: suspend (RemoteCore) -> Unit) {
        val core = chat.device?.core ?: return
        session.act { work(core) }
    }

    override fun approve(card: String, forProject: Boolean) = ask { it.approve(card, forProject) }
    override fun deny(card: String) = ask { it.deny(card, null) }
    override fun answerPlan(request: String, approve: Boolean) = ask { it.answerPlan(chat.id, request, approve, null) }
    override fun answerQuestions(request: String, answers: List<QuestionAnswer>) = ask { it.answerQuestions(chat.id, request, answers) }
    override fun cancelMessage(id: String) = ask { it.cancelMessage(chat.id, id) }

    // Memories are synced, so this phone takes the change back itself.
    override fun undoMemory(change: MemoryUndoView) = session.act { session.core.undoMemoryChange(change.memoryId, change.changeId) }
    override fun openMemory() = session.show(Place.Memory)

    override val filesStayOn get() = if (chat.device == null) session.copy(chat.id)?.ownerName?.ifEmpty { null } ?: "another device" else null

    override fun openFile(seq: ULong, file: AttachmentView) = ask {
        val path = it.openAttachment(chat.id, seq, file.id)
        if (!session.files.open(path, file.name, file.mediaType)) session.lastError = "No app on this phone opens ${file.name}."
    }
}

val ChatState.runs get() = this == ChatState.RUNNING || this == ChatState.NEEDS_YOU
