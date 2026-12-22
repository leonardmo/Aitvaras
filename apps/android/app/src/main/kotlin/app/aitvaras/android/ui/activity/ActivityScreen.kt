package app.aitvaras.android.ui.activity

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.approve
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.ScreenTitle
import app.aitvaras.android.ui.SearchField
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.age
import app.aitvaras.android.ui.chat.RequestCard
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.ActivityOutcome
import uniffi.aitvaras_viewmodels.ActivityRow
import uniffi.aitvaras_viewmodels.ActivitySearch
import uniffi.aitvaras_viewmodels.ApprovalCardView

/** One waiting approval, answered on the device that asks. */
@Composable
fun WaitingCardView(session: Session, device: PairedDevice, card: ApprovalCardView, inputs: CardInputs) = RequestCard(
    RequestContent.of(card.title, card.summary, card.detail, card.warnings, card.blocked, title = card.title),
    listOfNotNull(card.projectName, "on ${device.row.name}").joinToString(" "), card.canAllowForProject, inputs, conversation = card.conversation,
    deny = { session.act { device.core.deny(card.id, null) } },
    approve = { forProject -> session.act { device.core.approve(card, forProject) } },
)

/**
 * What waits for the user on any device, then this phone's own log, newest
 * first. Each device keeps its own log; a card is answered on the device
 * that asks.
 */
@Composable
fun ActivityScreen(session: Session) {
    val log = session.activity
    val list = rememberLazyListState()
    val inputs = remember { mutableStateMapOf<String, CardInputs>() }
    var query by remember { mutableStateOf("") }
    var results by remember { mutableStateOf<ActivitySearch?>(null) }
    var target by remember { mutableStateOf<ULong?>(null) }
    val rows = remember(log.rows) { log.rows.asReversed() }

    LaunchedEffect(query, log.total) {
        val words = query.trim()
        results = null
        if (words.isEmpty()) return@LaunchedEffect
        // Waits for a pause in typing; the next key cancels this.
        delay(120)
        session.act { session.core.searchActivity(words, 50u).let { if (query.trim() == words) results = it } }
    }
    LaunchedEffect(list) {
        snapshotFlow { list.layoutInfo.visibleItemsInfo.mapNotNull { (it.key as? Long)?.toULong() } }.collect { shown ->
            val first = log.rows.firstOrNull()?.seq ?: return@collect
            val last = log.rows.last().seq
            val oldest = shown.minOrNull() ?: return@collect
            val newest = shown.max()
            // Retention leaves the log starting anywhere, so only more rows say there are more.
            if (oldest < first + EDGE && log.rows.size < log.total - log.newer) log.around(oldest)
            else if (log.newer > 0 && newest + EDGE > last) log.around(newest)
        }
    }

    LazyColumn(Modifier.fillMaxSize(), list) {
        item(key = "title") { ScreenTitle("Activity", if (log.total == 1L) "1 entry" else "%,d entries".format(log.total)) }
        val waiting = session.approvals
        if (waiting.isNotEmpty()) {
            item(key = "waiting") { GroupTitle("Waiting for you") }
            items(waiting, key = { "card ${it.device.id} ${it.card.id}" }) { (device, card) ->
                Box(Modifier.padding(horizontal = T.Space.lg, vertical = T.Space.sm)) {
                    WaitingCardView(session, device, card, inputs.getOrPut("${device.id} ${card.id}") { CardInputs() })
                }
            }
        }
        item(key = "search") { SearchField(query, "Search activity") { query = it } }
        val found = results
        if (query.isNotBlank()) {
            if (found != null) {
                item(key = "matches") {
                    GroupTitle(
                        when (found.total) {
                            0uL -> "No matches"
                            1uL -> "1 match"
                            else -> "${found.total} matches"
                        },
                    )
                }
                items(found.hits, key = { "hit ${it.seq}" }) { hit ->
                    ListRow(hit.summary, "#${hit.seq}, ${age(hit.createdMs)}", onClick = {
                        target = hit.seq
                        log.around(hit.seq)
                        query = ""
                    })
                }
            }
        } else {
            if (log.hasLoaded && log.total == 0L) item(key = "empty") { EmptyState("Nothing yet", "What agents do on this phone shows up here.") }
            if (log.newer > 0) item(key = "newer") {
                Box(Modifier.fillMaxWidth().padding(T.Space.sm), contentAlignment = Alignment.Center) {
                    AitvarasButton("Jump to latest (${log.newer} newer)") {
                        target = null
                        log.toEnd()
                    }
                }
            }
            items(rows, key = { it.seq.toLong() }) { Entry(it, it.seq == target) }
        }
    }
    // A hit opens in place, once its rows are here.
    LaunchedEffect(target, rows) {
        val index = rows.indexOfFirst { it.seq == target }
        if (index >= 0) {
            val before = list.layoutInfo.totalItemsCount - rows.size
            list.scrollToItem((before + index - 2).coerceAtLeast(0))
        }
    }
}

private const val EDGE = 20uL

@Composable
private fun Entry(row: ActivityRow, found: Boolean) {
    var open by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().background(if (found) T.Color.Surface.selection() else T.Color.Surface.content())
            .clickable(onClickLabel = if (open) "Hide details" else "Show details") { open = !open }
            .heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.lg, vertical = T.Space.sm),
        verticalArrangement = Arrangement.spacedBy(T.Space.xs),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(T.Icon.badge).clip(CircleShape).background(row.outcome.color))
            Column(Modifier.weight(1f)) {
                Text(
                    row.summary, color = T.Color.Text.primary(), style = TypeRole.Body.style(), maxLines = if (open) Int.MAX_VALUE else 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    listOfNotNull(row.outcomeText, row.projectName, age(row.createdMs)).joinToString(", "), color = T.Color.Text.secondary(),
                    style = TypeRole.Footnote.style(),
                )
                if (row.warnings.isNotEmpty()) Text(row.warnings.joinToString(", "), color = T.Color.Risk.text(), style = TypeRole.Footnote.style())
            }
        }
        if (open) SelectionContainer(Modifier.padding(start = T.Icon.badge + T.Space.md)) {
            Text(listOfNotNull(row.tool, row.detail).joinToString("\n"), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
}

private val ActivityOutcome.color
    @Composable get() = when (this) {
        ActivityOutcome.SUCCEEDED -> T.Color.State.finished()
        ActivityOutcome.FAILED -> T.Color.State.failed()
        ActivityOutcome.DENIED, ActivityOutcome.CANCELLED, ActivityOutcome.INTERRUPTED -> T.Color.State.stopped()
    }
