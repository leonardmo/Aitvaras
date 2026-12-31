package app.aitvaras.android.ui.memory

import androidx.compose.foundation.layout.offset
import app.aitvaras.android.ui.LineButton
import android.text.format.DateUtils
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.Memories
import app.aitvaras.android.session.MemoryWords
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.edit
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Chip
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.PageSearch
import app.aitvaras.android.ui.PlacePage
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SheetGroupTitle
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.Tag
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.age
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.chats.icon
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.group
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.MemoryChangeRow
import uniffi.aitvaras_viewmodels.MemoryEditInput
import uniffi.aitvaras_viewmodels.MemoryFilter
import uniffi.aitvaras_viewmodels.MemoryKindFilter
import uniffi.aitvaras_viewmodels.MemoryPageItem
import uniffi.aitvaras_viewmodels.MemoryRow
import uniffi.aitvaras_viewmodels.MemoryScopeFilter
import uniffi.aitvaras_viewmodels.MemoryScopeInput
import uniffi.aitvaras_viewmodels.MemorySection
import uniffi.aitvaras_viewmodels.MemoryStateFilter
import uniffi.aitvaras_viewmodels.MemoryStateView
import uniffi.aitvaras_viewmodels.NewMemoryInput

/** What agents remember (pages.md, "Memory"). */
@Composable
fun MemoryScreen(session: Session) {
    val memories = session.memories
    val filter = memories.filter
    var searching by rememberSaveable { mutableStateOf(filter.search.isNotEmpty()) }
    var editing by remember { mutableStateOf<Editing?>(null) }
    val rows = memories.list.rows

    PlacePage("Memory", {
        IconAction(R.drawable.sym_search, "Search memory", size = 22.dp) {
            if (searching) memories.show(filter.copy(search = ""))
            searching = !searching
        }
        IconAction(R.drawable.sym_add, "Add a memory", size = 22.dp) { editing = Editing(null) }
    }) {
        if (searching) item(key = "search") { PageSearch(filter.search, "Search memory", { searching = false }) { memories.show(filter.copy(search = it)) } }
        item(key = "filter") { Filters(session, filter, memories::show) }
        if (memories.list.hasLoaded && rows.isEmpty()) item(key = "empty") { Empty(filter) }
        for ((section, inside) in rows.groupBy { it.section }) group("section $section", section.title, inside, { it.key }) { row ->
            when (val item = row.item) {
                is MemoryPageItem.Change -> ChangeLine(item.change) { session.act { session.core.undoMemoryChange(item.change.memoryId, item.change.id) } }
                is MemoryPageItem.Memory -> MemoryLine(
                    item.memory, section, open = { editing = Editing(item.memory) },
                    restore = { session.act { session.core.restoreMemory(item.memory.id) } }, erase = { memories.erase(session, item.memory) },
                )
            }
        }
    }
    editing?.let { MemorySheet(session, it.memory) { editing = null } }
    memories.erasing?.let { question ->
        Ask(
            "Delete this memory now?", { memories.answerErase(session, question, false) },
            confirm = { AitvarasButton("Delete Now", kind = ButtonKind.DestructiveConfirm) { memories.answerErase(session, question, true) } },
        ) { AskText("${question.summary}\n\nIt will be erased on all your devices, with its history. This can’t be undone.") }
    }
}

private enum class Filtering { Scope, State, Kind }

/** What is shown, as three chips; each opens its choices. */
@Composable
private fun Filters(session: Session, filter: MemoryFilter, show: (MemoryFilter) -> Unit) {
    var choosing by remember { mutableStateOf<Filtering?>(null) }
    val projects = session.projects.rows.filterNot { it.isGeneral }
    val scopes = listOf<Option<MemoryScopeFilter>>(Option(MemoryScopeFilter.All, "Everywhere"), Option(MemoryScopeFilter.General, "General only")) +
        projects.map { Option<MemoryScopeFilter>(MemoryScopeFilter.Project(it.id), it.name) }
    val states = listOf(Option(MemoryStateFilter.IN_USE, "In use"), Option(MemoryStateFilter.ARCHIVED, "Archived"), Option(MemoryStateFilter.TRASH, "Trash"))
    val kinds = listOf(
        Option(MemoryKindFilter.ALL, "All kinds"), Option(MemoryKindFilter.ALWAYS_KNOWN, "Always known"), Option(MemoryKindFilter.LOCAL_MODELS_ONLY, "Local models only"),
    )
    fun <Value> name(options: List<Option<Value>>, value: Value) = options.firstOrNull { it.value == value }?.title ?: "A project"
    FlowRow(Modifier.padding(bottom = T.Space.sm), horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        Chip(name(scopes, filter.scope), symbol = R.drawable.sym_folder) { choosing = Filtering.Scope }
        Chip(name(states, filter.state)) { choosing = Filtering.State }
        Chip(name(kinds, filter.kind)) { choosing = Filtering.Kind }
    }
    val close = { choosing = null }
    when (choosing) {
        Filtering.Scope -> Sheet("Used in", close) {
            OptionList(scopes, filter.scope) {
                close()
                show(filter.copy(scope = it))
            }
        }
        Filtering.State -> Sheet("Show", close) {
            OptionList(states, filter.state) {
                close()
                show(filter.copy(state = it))
            }
        }
        Filtering.Kind -> Sheet("Kind", close) {
            OptionList(kinds, filter.kind) {
                close()
                show(filter.copy(kind = it))
            }
        }
        null -> {}
    }
}

/** What the sheet edits; no memory when the user adds one. */
private class Editing(val memory: MemoryRow?)

@Composable
private fun Empty(filter: MemoryFilter) = when {
    filter.search.isNotBlank() -> EmptyState("No matches")
    filter.state == MemoryStateFilter.IN_USE -> EmptyState("Nothing remembered yet", "Facts appear here as you chat. You can edit or forget each one.")
    filter.state == MemoryStateFilter.ARCHIVED -> EmptyState("Nothing archived", "When there are too many, the least used are archived.")
    else -> EmptyState("Trash is empty")
}

private val MemorySection.title
    get() = when (this) {
        MemorySection.RECENT_CHANGES -> "Recent changes"
        MemorySection.ALWAYS_KNOWN -> "Always known"
        MemorySection.MEMORIES -> "Memories"
        MemorySection.ARCHIVED -> "Archived"
        MemorySection.TRASH -> "Trash"
    }

@Composable
private fun ChangeLine(change: MemoryChangeRow, undo: (() -> Unit)?) =
    ListRow(MemoryWords.change(change), "${MemoryWords.by(change.by)}, ${age(change.atMs)}") {
        if (change.canUndo && undo != null) LineButton("Undo", onClick = undo)
    }

/** The fact; where it is used and what holds it back are tags below it. */
@Composable
internal fun MemoryLine(memory: MemoryRow, section: MemorySection, open: () -> Unit, restore: () -> Unit, erase: () -> Unit) {
    val state = memory.state
    val context = LocalContext.current
    val known = section == MemorySection.ALWAYS_KNOWN
    ListRow(
        memory.title,
        onClick = if (state is MemoryStateView.Trashed) null else open,
        below = {
            if (memory.text.isNotBlank() && memory.text.trim().trimEnd('.') != memory.title.trim().trimEnd('.')) Text(
                memory.text, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            )
            if (known) Text("${MemoryWords.source(memory.source)}, ${age(memory.changedMs)}", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            val tags = memory.projectId != null || memory.sensitive
            if (!known || tags) FlowRow(
                Modifier.padding(top = 3.dp), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalArrangement = Arrangement.spacedBy(T.Space.xs),
                itemVerticalAlignment = Alignment.CenterVertically,
            ) {
                if (memory.projectId != null) Tag(MemoryWords.scope(memory), R.drawable.sym_folder)
                if (memory.sensitive) Tag("Local models only", R.drawable.sym_lock)
                if (!known) Text(
                    if (state is MemoryStateView.Trashed) {
                        "Erased on " + DateUtils.formatDateTime(context, state.eraseAtMs.toLong(), DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH)
                    } else "${MemoryWords.source(memory.source)}, ${age(memory.changedMs)}",
                    color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
                )
            }
            if (state is MemoryStateView.Trashed) FlowRow(Modifier.offset(x = -T.Space.sm)) {
                LineButton("Restore", onClick = restore)
                LineButton("Delete Now…", onClick = erase)
            }
        },
    )
}

/** The limits the core enforces. */
private const val MAX_TITLE = 80
private const val MAX_TEXT = 600

/**
 * Adding or editing a memory, with its history. Only what the user changed
 * is sent, so a change an agent made meanwhile to another field stays.
 */
@Composable
internal fun MemorySheet(session: Session, memory: MemoryRow?, close: () -> Unit) = Sheet(if (memory == null) "Add memory" else "Edit memory", close) {
    var title by remember { mutableStateOf(memory?.title.orEmpty()) }
    var text by remember { mutableStateOf(memory?.text.orEmpty()) }
    var project by remember { mutableStateOf(memory?.projectId) }
    var alwaysKnown by remember { mutableStateOf(memory?.alwaysKnown ?: false) }
    var localOnly by remember { mutableStateOf(memory?.sensitive ?: false) }
    var history by remember { mutableStateOf<List<MemoryChangeRow>>(emptyList()) }
    var choosing by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf(false) }
    LaunchedEffect(memory?.id) { if (memory != null) session.act { history = session.core.memoryHistory(memory.id) } }
    val fits = title.codePointCount(0, title.length) <= MAX_TITLE && text.codePointCount(0, text.length) <= MAX_TEXT
    fun scope(id: String?) = if (id == null) MemoryScopeInput.General else MemoryScopeInput.Project(id)

    if (choosing) {
        SheetGroupTitle("Used in", first = true)
        val projects = session.projects.rows.filterNot { it.isGeneral }.map { Option<String?>(it.id, it.name, symbol = it.icon.drawable) }
        OptionList(listOf(Option<String?>(null, "Everywhere", symbol = R.drawable.sym_language)) + projects, project) {
            project = it
            choosing = false
        }
        return@Sheet
    }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        var titleField by rememberField(title)
        var textField by rememberField(text)
        WellField(titleField, "Title") {
            titleField = it
            title = it.text
        }
        WellField(textField, "What to remember", lines = 3, maxLines = 10) {
            textField = it
            text = it.text
        }
        if (!fits) {
            Text(
                "At most $MAX_TITLE characters for the title and $MAX_TEXT for the text.", Modifier.padding(horizontal = 14.dp), color = T.Color.Accent.destructive(),
                style = TypeRole.Footnote.style(),
            )
        }
    }
    val name = session.projects.rows.firstOrNull { it.id == project }?.name ?: if (project == null) "Everywhere" else "A project"
    Spacer(Modifier.height(T.Space.lg))
    Group {
        ListRow("Used in", onClick = { choosing = true }) { Next(name) }
        SwitchRow("Always known", "", alwaysKnown) { alwaysKnown = it }
        SwitchRow("Local models only", "", localOnly) { localOnly = it }
    }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        AitvarasButton("Save", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = fits && !saving && title.isNotBlank() && text.isNotBlank()) {
            saving = true
            session.act {
                try {
                    if (memory == null) {
                        session.core.addMemory(NewMemoryInput(title.trim(), text.trim(), scope(project), alwaysKnown, localOnly))
                    } else {
                        session.core.editMemory(
                            memory.id,
                            MemoryEditInput(
                                title.trim().takeIf { it != memory.title }, text.trim().takeIf { it != memory.text },
                                if (project == memory.projectId) null else scope(project),
                                alwaysKnown.takeIf { it != memory.alwaysKnown }, localOnly.takeIf { it != memory.sensitive },
                            ),
                        )
                    }
                    close()
                } finally {
                    saving = false
                }
            }
        }
        if (memory != null && memory.state is MemoryStateView.Archived) {
            AitvarasButton("Restore", Modifier.fillMaxWidth()) {
                close()
                session.act { session.core.restoreMemory(memory.id) }
            }
        }
        if (memory != null) {
            AitvarasButton("Move to Trash", Modifier.fillMaxWidth(), ButtonKind.Destructive) {
                close()
                session.act { session.core.trashMemory(memory.id) }
            }
        }
    }
    if (history.isNotEmpty()) {
        SheetGroupTitle("History")
        Group { for (change in history) ChangeLine(change, null) }
    }
}
