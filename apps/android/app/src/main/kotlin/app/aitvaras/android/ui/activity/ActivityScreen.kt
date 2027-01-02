package app.aitvaras.android.ui.activity

import android.text.format.DateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.ActivityLog
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.Explain
import app.aitvaras.android.session.Explaining
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.approve
import app.aitvaras.android.session.explain
import app.aitvaras.android.session.hasLog
import app.aitvaras.android.session.logNote
import app.aitvaras.android.session.takesUpkeep
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.PageSearch
import app.aitvaras.android.ui.PlacePage
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.age
import app.aitvaras.android.ui.chat.ExplainBlock
import app.aitvaras.android.ui.chat.RequestCard
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.android.ui.chat.Warnings
import app.aitvaras.android.ui.chat.monoText
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.diagonal
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.group
import app.aitvaras.android.ui.rememberToday
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.ActivityOutcome
import uniffi.aitvaras_viewmodels.ActivityRow
import uniffi.aitvaras_viewmodels.ActivitySearch
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ExplainTarget

/** One waiting approval, answered on the device that asks. */
@Composable
fun WaitingCardView(session: Session, device: PairedDevice, card: ApprovalCardView, inputs: CardInputs, open: (() -> Unit)? = null, chat: String? = null) = RequestCard(
    RequestContent.of(card.title, card.summary, card.detail, card.warnings, card.blocked, title = card.title, hosts = card.hosts, command = card.command).copy(unreviewed = card.unreviewed).allowing(card.alwaysCommand).forChat(card.forChat)
        .publishing(card.publish, card.title).onServer(card.server, card.title),
    ActivityWords.place(card.projectName, chat, device.row.name), card.canAllowForProject, inputs,
    conversation = card.conversation, forChat = card.forChat, open = open,
    // The core doesn't explain commands on a server.
    explain = if (card.server == null) session.explain(device, card.chat, ExplainTarget.Card(card.id)) else null,
    approveServers = { look, change, always -> session.act { device.core.approveServers(card.id, look, change, always) } },
    deny = { session.act { device.core.deny(card.id, null) } },
    approve = { forProject -> session.act { device.core.approve(card, forProject) } },
)

/**
 * What waits for the user on any device, then the log of this phone or of
 * the device chosen, newest first. Each device keeps its own log; a card is
 * answered on the device that asks.
 */
@Composable
fun ActivityScreen(session: Session, clock: () -> Long = System::currentTimeMillis) {
    val others = session.devices.filter { it.hasLog }
    /** The other device whose log is chosen; null is this phone. */
    var chosen by remember { mutableStateOf<String?>(null) }
    var choosing by remember { mutableStateOf(false) }
    val device = others.firstOrNull { it.id == chosen }
    val reachable = device?.takeIf { it.takesUpkeep }
    DisposableEffect(reachable) {
        session.showLog(reachable)
        onDispose { session.showLog(null) }
    }
    // Unpaired: back to this phone, also if it is paired again later.
    if (session.devicesLoaded && session.devices.none { it.id == chosen }) LaunchedEffect(chosen) { chosen = null }
    val theirs = session.deviceLog?.takeIf { it.device === device }
    // Empty while the chosen device can't show its log.
    val log = if (device == null) session.activity else theirs?.log ?: remember(device) { ActivityLog {} }
    val list = rememberLazyListState()
    val inputs = remember { mutableStateMapOf<String, CardInputs>() }
    var query by remember { mutableStateOf("") }
    var results by remember { mutableStateOf<ActivitySearch?>(null) }
    var target by remember(device) { mutableStateOf<ULong?>(null) }
    val rows = remember(log.rows) { log.rows.asReversed() }

    LaunchedEffect(query, log) { results = null }
    LaunchedEffect(query, log, log.total) {
        val words = query.trim()
        if (words.isEmpty() || device != null && reachable == null) return@LaunchedEffect
        // Waits for a pause in typing, or in a busy log; the next key or entry cancels this.
        delay(if (results == null) 120 else 1_000)
        session.act {
            val found = if (reachable != null) reachable.core.searchActivity(words, 50u) else session.core.searchActivity(words, 50u)
            // Another log or other words may be chosen meanwhile.
            if (query.trim() == words && chosen == device?.id) results = found
        }
    }
    LaunchedEffect(list, log) {
        snapshotFlow { list.layoutInfo.visibleItemsInfo.mapNotNull { ActivityWords.seq(it.key) } }.collect { shown ->
            val first = log.rows.firstOrNull()?.seq ?: return@collect
            val last = log.rows.last().seq
            val oldest = shown.minOrNull() ?: return@collect
            val newest = shown.max()
            // Retention leaves the log starting anywhere, so only more rows say there are more.
            if (oldest < first + EDGE && log.rows.size < log.total - log.newer) log.around(oldest)
            else if (log.newer > 0 && newest + EDGE > last) log.around(newest)
        }
    }

    var searching by rememberSaveable { mutableStateOf(false) }
    val today = rememberToday(clock)
    // By date: the titles change at midnight, and the rows below stay as they are.
    val days = remember(rows, today.zone) { rows.groupBy { ActivityWords.date(it.createdMs.toLong(), today.zone) } }
    PlacePage("Activity", {
        IconAction(R.drawable.sym_search, "Search activity", size = 22.dp) {
            if (searching) query = ""
            searching = !searching
        }
    }, list) {
        val waiting = session.approvals
        if (waiting.isNotEmpty()) {
            item(key = "waiting") { GroupTitle("Waiting for you") }
            items(waiting, key = { "card ${it.device.id} ${it.card.id}" }) { (device, card) ->
                val chat = card.chat?.let { id -> device.chat(id) }
                Box(Modifier.animateItem().padding(bottom = T.Space.xl)) {
                    WaitingCardView(
                        session, device, card, inputs.getOrPut("${device.id} ${card.id}") { CardInputs() }, chat?.let { { session.open(device, it.id) } }, chat?.title,
                    )
                }
            }
        }
        val kept = session.undelivered
        if (kept.isNotEmpty()) item(key = "undelivered") { UndeliveredGroup(kept) { session.deleteUndelivered(it) } }
        if (others.isNotEmpty()) item(key = "device") {
            Group { ListRow("Log of", symbol = device?.row?.symbol ?: R.drawable.sym_mobile, onClick = { choosing = true }) { Next(device?.row?.name ?: "This phone") } }
        }
        // A newer device, and nothing of its log can be read here.
        val note = device?.logNote ?: "Update this phone to see its log.".takeIf { device?.row?.unread == true && !log.hasLoaded }
        if (device != null && note != null) {
            item(key = "away") { EmptyState("No log from ${device.row.name}", note) }
            return@PlacePage
        }
        if (searching) item(key = "search") { PageSearch(query, "Search activity", { searching = false }) { query = it } }
        val found = results
        if (query.isNotBlank()) {
            if (found != null) {
                if (found.hits.isEmpty()) item(key = "no matches") { EmptyState("No matches") }
                group("hits", if (found.total == 1uL) "1 match" else "${found.total} matches", found.hits, { it.seq.toLong() }) { hit ->
                    ListRow(hit.summary, age(hit.createdMs), onClick = {
                        target = hit.seq
                        log.around(hit.seq)
                        query = ""
                        searching = false
                    }) { Next() }
                }
            }
        } else {
            if (log.hasLoaded && log.total == 0L && waiting.isEmpty()) item(key = "empty") { EmptyState("Nothing yet", if (device == null) "What this phone does shows up here. An agent’s actions are in the log of the device it runs on." else "What agents do there shows up here.") }
            if (log.newer > 0) item(key = "newer") {
                Box(Modifier.fillMaxWidth().padding(bottom = T.Space.md), contentAlignment = Alignment.Center) {
                    AitvarasButton("Jump to latest (${log.newer} newer)") {
                        target = null
                        log.toEnd()
                    }
                }
            }
            for ((day, inside) in days) group("day $day", ActivityWords.day(day, today.day), inside, { it.seq.toLong() }) { entry ->
                Entry(entry, today.zone, entry.seq == target, theirs?.explaining(entry.seq), theirs?.let { session.explain(it.device, entry) })
            }
        }
    }
    if (choosing) Sheet("Log of", { choosing = false }) {
        val options = listOf(Option<String?>(null, "This phone", symbol = R.drawable.sym_mobile)) +
            others.map { Option<String?>(it.id, it.row.name, if (it.takesChats) "" else it.awayWords, it.row.symbol) }
        OptionList(options, device?.id) {
            chosen = it
            choosing = false
        }
    }
    // A hit opens in place, once its rows are here.
    LaunchedEffect(target, rows) {
        if (rows.none { it.seq == target }) return@LaunchedEffect
        // The rows above it: those of its day and of the days before, each with a title and an end.
        val before = list.layoutInfo.totalItemsCount - days.values.sumOf { it.size + 2 }
        var index = 0
        for (inside in days.values) {
            val at = inside.indexOfFirst { it.seq == target }
            index += if (at >= 0) at + 1 else inside.size + 2
            if (at >= 0) break
        }
        list.scrollToItem((before + index - 2).coerceAtLeast(0))
    }
}

private const val EDGE = 20uL

@Composable
private fun Entry(row: ActivityRow, zone: ZoneId, found: Boolean, explaining: Explaining?, explain: Explain?) {
    var open by remember { mutableStateOf(false) }
    val context = LocalContext.current
    Column(Modifier.background(if (found) T.Color.Surface.selection() else Color.Transparent).clickable(onClickLabel = if (open) "Hide details" else "Show details") { open = !open }) {
        ListRow(
            row.summary, ActivityWords.line(row.chatTitle, row.projectName, row.outcomeText), lead = { OutcomeTile(row.outcome) },
            below = {
                Warnings(row.warnings)
                if (open) SelectionContainer(Modifier.padding(top = T.Space.xs)) {
                    Text(listOfNotNull(row.tool, row.detail).joinToString("\n"), color = T.Color.Text.secondary(), style = monoText())
                }
                if (open && explaining != null && explain != null) ExplainBlock(explaining, explain)
            },
        ) {
            val time = DateFormat.getTimeFormat(context).apply { timeZone = TimeZone.getTimeZone(zone) }
            Text(time.format(Date(row.createdMs.toLong())), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().copy(fontFeatureSettings = "tnum"))
        }
    }
}

/** How it went: a check, a cross for what didn't happen, a red mark for what failed. */
@Composable
private fun OutcomeTile(outcome: ActivityOutcome) {
    val ground = when (outcome) {
        ActivityOutcome.SUCCEEDED -> Modifier.background(T.Gradient.finished().diagonal())
        ActivityOutcome.FAILED -> Modifier.background(T.Color.State.failed())
        ActivityOutcome.DENIED, ActivityOutcome.CANCELLED, ActivityOutcome.INTERRUPTED -> Modifier.background(T.Color.Fill.pressed())
    }
    Box(Modifier.size(26.dp).clip(CircleShape).then(ground), contentAlignment = Alignment.Center) {
        when (outcome) {
            ActivityOutcome.SUCCEEDED -> Symbol(R.drawable.sym_check, tint = Color.White, size = 14.dp)
            ActivityOutcome.FAILED -> Symbol(R.drawable.sym_priority_high, tint = Color.White, size = 14.dp)
            ActivityOutcome.DENIED, ActivityOutcome.CANCELLED, ActivityOutcome.INTERRUPTED -> Symbol(R.drawable.sym_close, size = 14.dp)
        }
    }
}

object ActivityWords {
    /** "Website, Draft release notes, on Server": what is allowed there runs there. */
    fun place(project: String?, chat: String?, device: String) =
        if (chat == null) listOfNotNull(project, "on $device").joinToString(" ") else listOfNotNull(project, chat, "on $device").joinToString(", ")

    /** "Fix flaky sync test, Website, ran automatically". */
    fun line(chat: String?, project: String?, outcome: String): String {
        val place = listOfNotNull(chat, project)
        return if (place.isEmpty()) outcome else (place + outcome.replaceFirstChar { it.lowercase() }).joinToString(", ")
    }

    /** "Today", "Yesterday", "Monday, December 14". */
    fun day(day: LocalDate, today: LocalDate, locale: Locale = Locale.getDefault()): String = when (day) {
        today -> "Today"
        today.minusDays(1) -> "Yesterday"
        else -> day.format(DateTimeFormatter.ofPattern(DateFormat.getBestDateTimePattern(locale, if (day.year == today.year) "EEEEMMMMd" else "yMMMMd"), locale))
    }

    fun date(ms: Long, zone: ZoneId): LocalDate = Instant.ofEpochMilli(ms).atZone(zone).toLocalDate()

    /** The log's rows by their number; everything else in the list has a key of another kind. */
    fun seq(key: Any): ULong? = (key as? String)?.takeIf { it.startsWith("day ") }?.substringAfterLast(' ')?.toULongOrNull()
}
