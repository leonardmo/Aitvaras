package app.aitvaras.android.ui.chat

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.drawable
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.MemoryUndoView
import uniffi.aitvaras_viewmodels.QuestionAnswer

@Composable
fun ChatScreen(session: Session, chat: OpenChat) {
    BackHandler { session.closeChat() }
    val summary = chat.summary
    // What the user reads isn't news any more, also when it arrives while they look.
    LaunchedEffect(chat, summary?.unseen) {
        if (summary?.unseen == true) session.act { chat.device.core.markChatSeen(chat.id) }
    }
    val actions = remember(chat) { Actions(session, chat) }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        Header(session, chat)
        HorizontalDivider(color = T.Color.Line.separator())
        Box(Modifier.weight(1f)) { Rows(chat, actions) }
        Composer(session, chat)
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
            val from = summary?.continuedFrom?.let { link ->
                val name = session.devices.firstOrNull { it.row.id == link.device }?.row?.name
                if (name == null) "continued from another chat" else "continued from $name"
            }
            Text(
                listOfNotNull(summary?.agentTitle, chat.device.row.name, from).joinToString(" · "), color = T.Color.Text.secondary(),
                maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(),
            )
        }
    }
}

/** The transcript, newest at the bottom. It follows the end until the user scrolls away. */
@Composable
private fun Rows(chat: OpenChat, actions: RowActions) {
    val transcript = chat.transcript
    val list = rememberLazyListState()
    var follows by remember(chat) { mutableStateOf(true) }
    val rows = remember(transcript.rows) { transcript.rows.filter { !it.grouped || it.activity != null }.asReversed() }

    // Only the user's own scrolling decides whether to follow.
    LaunchedEffect(list) {
        snapshotFlow { list.isScrollInProgress to list.atEnd }.collect { (scrolls, atEnd) ->
            if (scrolls) follows = atEnd && transcript.newer == 0L
        }
    }
    LaunchedEffect(rows, transcript.streaming, follows) {
        if (follows && !list.isScrollInProgress) list.scrollToItem(0)
    }
    LoadsMore(list, transcript, follows)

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
        items(rows, key = { it.seq.toLong() }) { TranscriptRowView(it, chat::inputs, actions) }
    }
    if (!follows) {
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
            val first = transcript.rows.firstOrNull()?.seq
            val last = transcript.rows.lastOrNull()?.seq
            val oldest = shown.minOrNull()
            val newest = shown.maxOrNull()
            when {
                first == null || last == null || oldest == null || newest == null -> null
                transcript.hasOlder && oldest < first + EDGE -> oldest
                transcript.newer > 0 && newest + EDGE > last -> newest
                else -> null
            }
        }.collect { seq -> if (seq != null) transcript.around(seq) }
    }
}

private const val EDGE = 20uL

private class Actions(private val session: Session, private val chat: OpenChat) : RowActions {
    private val device get() = chat.device.core

    override fun approve(card: String, forProject: Boolean) = session.act { device.approve(card, forProject) }
    override fun deny(card: String) = session.act { device.deny(card, null) }
    override fun answerPlan(request: String, approve: Boolean) = session.act { device.answerPlan(chat.id, request, approve, null) }
    override fun answerQuestions(request: String, answers: List<QuestionAnswer>) = session.act { device.answerQuestions(chat.id, request, answers) }
    override fun cancelMessage(id: String) = session.act { device.cancelMessage(chat.id, id) }

    // Memories are synced, so this phone takes the change back itself.
    override fun undoMemory(change: MemoryUndoView) = session.act { session.core.undoMemoryChange(change.memoryId, change.changeId) }
    override fun openMemory() = session.show(Place.Memory)
}

val ChatState.runs get() = this == ChatState.RUNNING || this == ChatState.NEEDS_YOU
