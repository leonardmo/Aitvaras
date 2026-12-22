package app.aitvaras.android.ui.memory

import android.text.format.DateUtils
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import app.aitvaras.android.R
import app.aitvaras.android.session.MemoryWords
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.ScreenTitle
import app.aitvaras.android.ui.SearchField
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.Tag
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.age
import app.aitvaras.android.ui.chat.LineButton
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
    var filtering by remember { mutableStateOf(false) }
    var editing by remember { mutableStateOf<Editing?>(null) }
    val rows = memories.list.rows

    LazyColumn(Modifier.fillMaxSize()) {
        item(key = "title") {
            ScreenTitle("Memory") {
                IconAction(R.drawable.sym_tune, "Filter") { filtering = true }
                IconAction(R.drawable.sym_add, "Add a memory") { editing = Editing(null) }
            }
        }
        item(key = "search") { SearchField(filter.search, "Search memory") { memories.show(filter.copy(search = it)) } }
        if (memories.list.hasLoaded && rows.isEmpty()) item(key = "empty") { Empty(filter) }
        for ((section, inside) in rows.groupBy { it.section }) {
            item(key = "section $section") { GroupTitle(section.title) }
            items(inside, key = { it.key }) { row ->
                when (val item = row.item) {
                    is MemoryPageItem.Change -> ChangeLine(item.change) { session.act { session.core.undoMemoryChange(item.change.memoryId, item.change.id) } }
                    is MemoryPageItem.Memory -> MemoryLine(
                        item.memory, open = { editing = Editing(item.memory) },
                        restore = { session.act { session.core.restoreMemory(item.memory.id) } }, erase = { memories.erase(session, item.memory) },
                    )
                }
            }
        }
    }
    if (filtering) FilterSheet(session, filter, memories::show) { filtering = false }
    editing?.let { MemorySheet(session, it.memory) { editing = null } }
    memories.erasing?.let { question ->
        AlertDialog(
            onDismissRequest = { memories.answerErase(session, question, false) },
            title = { Text("Delete this memory now?", style = TypeRole.Title3.style(T.FontWeight.semibold)) },
            text = {
                Text("${question.summary}\n\nIt will be erased on all your devices, with its history. This can’t be undone.", style = TypeRole.Body.style())
            },
            confirmButton = {
                AitvarasButton("Delete Now", kind = ButtonKind.DestructiveConfirm) { memories.answerErase(session, question, true) }
            },
            dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain) { memories.answerErase(session, question, false) } },
        )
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
        if (change.canUndo && undo != null) LineButton("Undo", undo)
    }

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MemoryLine(memory: MemoryRow, open: () -> Unit, restore: () -> Unit, erase: () -> Unit) {
    val state = memory.state
    val context = LocalContext.current
    Column(
        Modifier.fillMaxWidth().then(if (state is MemoryStateView.Trashed) Modifier else Modifier.clickable(onClickLabel = "Edit", onClick = open))
            .padding(horizontal = T.Space.lg, vertical = T.Space.sm),
        verticalArrangement = Arrangement.spacedBy(T.Space.xs),
    ) {
        Text(memory.title, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.medium))
        Text(memory.text, color = T.Color.Text.primary(), style = TypeRole.Body.style())
        val hint = if (state is MemoryStateView.Trashed) {
            "Erased on " + DateUtils.formatDateTime(context, state.eraseAtMs.toLong(), DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH)
        } else {
            "${MemoryWords.source(memory.source)}, ${age(memory.changedMs)}"
        }
        Text(hint, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        FlowRow(horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
            Tag(MemoryWords.scope(memory), if (memory.projectId == null) null else R.drawable.sym_folder)
            if (memory.sensitive) Tag("Local models only", R.drawable.sym_lock)
        }
        if (state is MemoryStateView.Trashed) FlowRow {
            LineButton("Restore", restore)
            LineButton("Delete Now…", erase)
        }
    }
}

@Composable
private fun FilterSheet(session: Session, filter: MemoryFilter, show: (MemoryFilter) -> Unit, close: () -> Unit) = Sheet("Show", close) {
    GroupTitle("State")
    OptionList(
        listOf(Option(MemoryStateFilter.IN_USE, "In use"), Option(MemoryStateFilter.ARCHIVED, "Archived"), Option(MemoryStateFilter.TRASH, "Trash")), filter.state,
    ) { show(filter.copy(state = it)) }
    GroupTitle("Kind")
    OptionList(
        listOf(
            Option(MemoryKindFilter.ALL, "All kinds"), Option(MemoryKindFilter.ALWAYS_KNOWN, "Always known"),
            Option(MemoryKindFilter.LOCAL_MODELS_ONLY, "Local models only"),
        ),
        filter.kind,
    ) { show(filter.copy(kind = it)) }
    GroupTitle("Used in")
    val projects = session.projects.rows.filterNot { it.isGeneral }.map { Option<MemoryScopeFilter>(MemoryScopeFilter.Project(it.id), it.name) }
    OptionList(listOf<Option<MemoryScopeFilter>>(Option(MemoryScopeFilter.All, "Everywhere"), Option(MemoryScopeFilter.General, "General only")) + projects, filter.scope) {
        show(filter.copy(scope = it))
    }
}

/** The limits the core enforces. */
private const val MAX_TITLE = 80
private const val MAX_TEXT = 600

/**
 * Adding or editing a memory, with its history. Only what the user changed
 * is sent, so a change an agent made meanwhile to another field stays.
 */
@Composable
private fun MemorySheet(session: Session, memory: MemoryRow?, close: () -> Unit) = Sheet(if (memory == null) "Add memory" else "Edit memory", close) {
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

    Column(Modifier.padding(horizontal = T.Space.lg), verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        OutlinedTextField(title, { title = it }, Modifier.fillMaxWidth(), label = { Text("Title") }, singleLine = true, isError = !fits)
        OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), label = { Text("What to remember") }, minLines = 3, isError = !fits)
        if (!fits) {
            Text(
                "At most $MAX_TITLE characters for the title and $MAX_TEXT for the text.", color = T.Color.State.failed(),
                style = TypeRole.Footnote.style(),
            )
        }
    }
    val name = session.projects.rows.firstOrNull { it.id == project }?.name ?: if (project == null) "Everywhere" else "A project"
    ListRow("Used in", name, onClick = { choosing = !choosing })
    if (choosing) {
        val projects = session.projects.rows.filterNot { it.isGeneral }.map { Option<String?>(it.id, it.name) }
        OptionList(listOf(Option<String?>(null, "Everywhere")) + projects, project) {
            project = it
            choosing = false
        }
    }
    SwitchRow("Always known", "", alwaysKnown) { alwaysKnown = it }
    SwitchRow("Local models only", "", localOnly) { localOnly = it }
    Column(Modifier.padding(horizontal = T.Space.lg), verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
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
        GroupTitle("History")
        for (change in history) ChangeLine(change, null)
    }
}
