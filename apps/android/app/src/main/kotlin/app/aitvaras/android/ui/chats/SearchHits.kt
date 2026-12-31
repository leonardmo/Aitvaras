package app.aitvaras.android.ui.chats

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import app.aitvaras.android.session.ChatFinder
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.DockRoom
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.fadedEnds
import app.aitvaras.android.ui.needsYouRow
import app.aitvaras.android.ui.systemTop
import app.aitvaras.tokens.AitvarasTokens as T

/** Search over all chats and copies, archived ones too: titles, then messages (chat.md, "Find and search"). The field is the dock. */
@Composable
fun SearchHits(session: Session, finder: ChatFinder) {
    val dock = LocalDock.current
    val all = session.allChats
    val query = finder.query.trim()
    val titles = if (finder.active) all.filter { it.chat.title.contains(query, ignoreCase = true) } else emptyList()
    val messages = all.filter { it.chat.id in finder.hits }
    val mark = T.Color.State.needsYouRow()
    LazyColumn(
        Modifier.fillMaxSize().fadedEnds { dock.room }, contentPadding = DockRoom({ dock.room }, LocalDensity.current, systemTop + T.Space.sm),
    ) {
        val problem = finder.problem
        when {
            !finder.active -> {}
            problem != null -> item { EmptyState(problem) }
            titles.isEmpty() && messages.isEmpty() -> item { EmptyState(if (finder.searching) "Searching…" else "No matches") }
        }
        hits("Chats", titles, false, { AnnotatedString(it.line) }) { session.open(it) }
        hits("Messages", messages, true, { row ->
            finder.hits[row.chat.id]?.preview?.takeIf { it.isNotBlank() }?.let { marked(around(it, query), query, mark) } ?: AnnotatedString(row.deviceName)
        }, { finder.hits[it.chat.id]?.count?.toInt() }) { row ->
            session.open(row)
            session.chat?.find(finder.query, finder.options, finder.hits[row.chat.id]?.rows?.firstOrNull())
        }
    }
}

private fun LazyListScope.hits(title: String, rows: List<ChatOnDevice>, plain: Boolean, line: (ChatOnDevice) -> AnnotatedString, matches: (ChatOnDevice) -> Int? = { null }, open: (ChatOnDevice) -> Unit) {
    if (rows.isEmpty()) return
    item(key = title) { GroupTitle(title, Modifier.animateItem()) }
    items(rows, key = { "$title ${it.device} ${it.chat.id}" }) { row -> ChatRow(row, Modifier.animateItem(), line(row), plain, matches = matches(row)) { open(row) } }
}

/** [text] on one line, starting shortly before the first place that matches [query], so that it is in view. */
fun around(text: String, query: String): String {
    val line = text.replace(Regex("\\s+"), " ").trim()
    val match = line.indexOf(query, ignoreCase = true)
    if (match <= BEFORE) return line
    val word = line.indexOf(' ', match - BEFORE) + 1
    return "…" + line.substring(if (word in 1..match) word else match)
}

/** How much of the line may come before the match. */
private const val BEFORE = 16

/** [text] with every place that matches [query] marked. */
fun marked(text: String, query: String, mark: Color): AnnotatedString = buildAnnotatedString {
    append(text)
    if (query.isEmpty()) return@buildAnnotatedString
    var at = text.indexOf(query, ignoreCase = true)
    while (at >= 0) {
        addStyle(SpanStyle(background = mark), at, at + query.length)
        at = text.indexOf(query, at + query.length, ignoreCase = true)
    }
}
