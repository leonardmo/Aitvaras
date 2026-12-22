package app.aitvaras.android.ui.chats

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import app.aitvaras.android.R
import app.aitvaras.android.session.ChatFinder
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.SearchField
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T

/** Search over all chats and copies, archived ones too, grouped by project (chat.md, "Find and search"). */
@Composable
fun SearchScreen(session: Session, finder: ChatFinder) {
    BackHandler { session.endSearch() }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val found = chatFolders(session.projects.rows, session.allChats.filter { it.chat.id in finder.hits }).filter { it.chats.isNotEmpty() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconAction(R.drawable.sym_arrow_back, "Back") { session.endSearch() }
            Box(Modifier.weight(1f).focusRequester(focus)) { SearchField(finder.query, "Search chats") { finder.ask(it) } }
            SearchOptions(finder)
        }
        val problem = finder.problem
        when {
            !finder.active -> {}
            problem != null -> EmptyState(problem)
            found.isEmpty() -> EmptyState(if (finder.searching) "Searching…" else "No matches")
        }
        LazyColumn(Modifier.weight(1f)) {
            for (folder in found) {
                item(key = "project ${folder.id}") {
                    Text(
                        folder.name, Modifier.padding(horizontal = T.Space.lg, vertical = T.Space.sm), color = T.Color.Text.secondary(),
                        style = TypeRole.Footnote.style(T.FontWeight.semibold),
                    )
                }
                items(folder.chats, key = { "${it.device} ${it.chat.id}" }) { row ->
                    val hit = finder.hits[row.chat.id]
                    val count = hit?.count?.toLong() ?: 0
                    ChatRow(row, {}, if (count == 1L) "1 match" else "$count matches") {
                        session.open(row)
                        session.chat?.find(finder.query, finder.options, hit?.rows?.firstOrNull())
                    }
                }
            }
        }
    }
}

/** What to look through, behind one button. */
@Composable
fun SearchOptions(finder: ChatFinder) {
    var open by remember { mutableStateOf(false) }
    IconAction(R.drawable.sym_tune, "Search in") { open = true }
    if (open) Sheet("Search in", { open = false }) {
        val options = finder.options
        SwitchRow("Tool output", "", options.toolOutput) { finder.ask(finder.query, options.copy(toolOutput = it)) }
        SwitchRow("Thinking", "", options.thinking) { finder.ask(finder.query, options.copy(thinking = it)) }
        SwitchRow("Attachment names", "", options.attachmentNames) { finder.ask(finder.query, options.copy(attachmentNames = it)) }
    }
}
