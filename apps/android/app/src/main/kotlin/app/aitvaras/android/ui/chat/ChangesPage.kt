package app.aitvaras.android.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.Changes
import app.aitvaras.android.session.DiffRow
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.EmptyState
import app.aitvaras.android.ui.ErrorBar
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.activity.WaitingCardView
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChangedFileRow
import uniffi.aitvaras_viewmodels.ChatWorktree
import uniffi.aitvaras_viewmodels.FileChangeKind
import uniffi.aitvaras_viewmodels.PullRequestDraft

/** A chat's files over the whole screen (changes-and-worktrees.md, "On the phone"): the list, or one file's diff, and the bar with what can be done. */
@Composable
fun ChangesPage(session: Session, changes: Changes, close: () -> Unit) {
    val summary = changes.device.chat(changes.chat)
    // A turn that began or ended changed files.
    LaunchedEffect(changes, summary?.state) { changes.refresh() }
    val file = changes.file
    Column(
        // Nothing under it can be pressed through it.
        Modifier.fillMaxSize().background(T.Color.Surface.content()).pointerInput(Unit) { detectTapGestures {} }.semantics { paneTitle = "Changes" }
            .windowInsetsPadding(WindowInsets.safeDrawing).padding(horizontal = T.Space.md, vertical = T.Space.xs),
        verticalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        ErrorBar(Modifier.fillMaxWidth())
        if (file != null) Head(file.path.substringAfterLast('/'), file.path.substringBeforeLast('/', "").ifEmpty { Changes.name(file.change) }, changes::closeFile)
        else Head("Changes", changes.place, close)
        val gone = summary?.worktree?.takeIf { it.gone }
        if (file == null) Notes(changes, gone)
        Box(Modifier.weight(1f).fillMaxWidth()) {
            val reason = changes.unavailable
            when {
                reason != null -> Column(Modifier.verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
                    EmptyState("Can't show the changes", reason)
                    AitvarasButton("Try Again", kind = ButtonKind.Primary, onClick = changes::refresh)
                }
                changes.view == null -> CircularProgressIndicator(Modifier.align(Alignment.Center).semantics { contentDescription = "Loading" }, color = T.Color.Text.secondary())
                file != null -> Diff(changes.diff)
                changes.files.isEmpty() -> Column(Modifier.verticalScroll(rememberScrollState())) {
                    if (changes.unpushed) EmptyState("Everything is committed", changes.committed) else EmptyState("No changes", "Files the chat changes show up here.")
                }
                else -> Files(changes)
            }
        }
        if (changes.hasBar) Bar(session, changes, gone != null)
    }
}

@Composable
private fun Head(title: String, below: String, back: () -> Unit) = Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
    IconAction(R.drawable.sym_chevron_left, "Back", onClick = back)
    Column(Modifier.weight(1f).heightIn(min = T.Control.touch), verticalArrangement = Arrangement.Center) {
        Text(title, Modifier.semantics { heading() }, color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style(T.FontWeight.semibold))
        if (below.isNotEmpty()) Text(below, color = T.Color.Text.secondary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
    }
}

/** "3 files in fix-login" */
private val Changes.place: String
    get() {
        val view = view ?: return ""
        return listOfNotNull((files.size + more).takeIf { it > 0 }?.let(Changes::count), view.branch).joinToString(" in ")
    }

private val Changes.committed: String
    get() {
        val branch = view?.branch ?: return ""
        val ahead = view?.ahead ?: 0u
        return if (view?.upstream == null) "$branch isn't pushed yet." else "$branch is ${if (ahead == 1u) "1 commit" else "$ahead commits"} ahead of origin."
    }

/** Where git and the chat disagree, or the files can't be committed. */
@Composable
private fun Notes(changes: Changes, gone: ChatWorktree?) {
    val idle = changes.step == Changes.Step.Idle
    val disagreement = changes.view?.disagreement
    if (gone != null) Note("This chat's worktree is gone. Its branch ${gone.branch} is still there.", "Recreate from Branch", idle, changes::recreateWorktree)
    else if (disagreement != null) Note(disagreement, "Use Git's State", idle, changes::acceptGitState)
    if (changes.conflicts && idle) Note("Some files have conflicts. Fix them or ask the agent, then commit.", "Refresh", true, changes::refresh)
}

@Composable
private fun Note(text: String, action: String, enabled: Boolean, act: () -> Unit) = Column(
    Modifier.fillMaxWidth().background(T.Color.Surface.card(), RoundedCornerShape(T.Radius.lg)).padding(T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.sm),
) {
    Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        Symbol(R.drawable.sym_fork_right, tint = T.Color.State.needsYou(), size = T.Icon.frameMd)
        Text(text, color = T.Color.Text.primary(), style = TypeRole.Body.style())
    }
    AitvarasButton(action, Modifier.align(Alignment.End), enabled = enabled, onClick = act)
}

@Composable
private fun Files(changes: Changes) = LazyColumn(Modifier.fillMaxSize()) {
    items(changes.files, key = { it.path }) { FileLine(it) { changes.open(it) } }
    if (changes.more > 0) item(key = "more") {
        Text("And ${changes.more} more", Modifier.padding(T.Space.md), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    }
}

@Composable
private fun FileLine(file: ChangedFileRow, open: () -> Unit) = Row(
    Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).clickable(role = Role.Button, onClick = open).heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.md, vertical = T.Space.xs)
        .clearAndSetSemantics { contentDescription = "${Changes.name(file.change)}: ${file.path}" + file.from?.let { ", renamed from $it" }.orEmpty() },
    horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
) {
    Text(
        Changes.letter(file.change), color = if (file.change == FileChangeKind.CONFLICTED) T.Color.Accent.destructive() else T.Color.Text.secondary(),
        style = monoText().copy(fontWeight = FontWeight.SemiBold),
    )
    Column(Modifier.weight(1f)) {
        Text(file.path.substringAfterLast('/'), color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style())
        val folder = file.path.substringBeforeLast('/', "")
        if (folder.isNotEmpty()) Text(folder, color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.StartEllipsis, style = TypeRole.Footnote.style())
    }
    Symbol(R.drawable.sym_chevron_right, tint = T.Color.Text.tertiary(), size = T.Icon.frameMd)
}

/** Long lines break: nobody reads code sideways on a phone. */
@Composable
private fun Diff(rows: List<DiffRow>?) {
    if (rows == null) return Box(Modifier.fillMaxSize()) { CircularProgressIndicator(Modifier.align(Alignment.Center).semantics { contentDescription = "Loading" }, color = T.Color.Text.secondary()) }
    if (rows.isEmpty()) return EmptyState("No text changes to show")
    SelectionContainer { LazyColumn(Modifier.fillMaxSize()) { items(rows) { DiffLine(it, monoText(T.TextTouch.caption.value)) } } }
}

@Composable
private fun DiffLine(row: DiffRow, style: TextStyle) {
    val ground = when (row.kind) {
        DiffRow.Kind.Added -> T.Color.State.finishedTint()
        DiffRow.Kind.Removed -> T.Color.Risk.fill()
        else -> Color.Transparent
    }
    Row(Modifier.fillMaxWidth().background(ground).padding(end = T.Space.sm)) {
        Text((if (row.kind == DiffRow.Kind.Removed) row.old else row.new)?.toString().orEmpty(), Modifier.widthIn(min = T.Space.s3xl).padding(end = T.Space.s), color = T.Color.Text.secondary(), textAlign = TextAlign.End, style = style)
        Text(
            row.sign, Modifier.widthIn(min = T.Space.lg).semantics { if (row.kind == DiffRow.Kind.Added) contentDescription = "Added" else if (row.kind == DiffRow.Kind.Removed) contentDescription = "Removed" },
            color = if (row.kind == DiffRow.Kind.Removed) T.Color.Risk.text() else T.Color.State.finished(), style = style,
        )
        Text(row.text, color = if (row.kind == DiffRow.Kind.Hunk) T.Color.Text.secondary() else T.Color.Text.primary(), style = style)
    }
}

/** What can be done now, above the keyboard. */
@Composable
private fun Bar(session: Session, changes: Changes, gone: Boolean) = Column(Modifier.fillMaxWidth().padding(vertical = T.Space.sm), verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
    changes.notice?.let { notice ->
        Text(
            notice, Modifier.cardRoom { 0 }.verticalScroll(rememberScrollState()).semantics { liveRegion = LiveRegionMode.Polite },
            color = if (changes.failed) T.Color.Accent.destructive() else T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
        )
    }
    val links = LocalUriHandler.current
    changes.opened?.let { address -> LineButton("Open in Browser") { runCatching { links.openUri(address) } } }
    when (val step = changes.step) {
        // Without its worktree there is only what went wrong to say.
        Changes.Step.Idle -> if (!gone) Idle(changes)
        Changes.Step.AsksDiscard -> {
            Sentence("Discard ${Changes.count(changes.files.size)}? Their changes are lost. This can't be undone.")
            Buttons {
                AitvarasButton("Cancel") { changes.step = Changes.Step.Idle }
                AitvarasButton("Discard", kind = ButtonKind.DestructiveConfirm, onClick = changes::discard)
            }
        }
        is Changes.Step.Request -> RequestForm(step.draft, { changes.step = Changes.Step.Idle }, changes::openRequest)
        // The card waits here, where it was asked for, and in Activity.
        is Changes.Step.Waits -> {
            var answered by remember(step) { mutableStateOf(false) }
            val card = changes.card
            LaunchedEffect(card != null) { if (card != null) answered = true }
            if (card != null) key(card.id) {
                Box(Modifier.cardRoom { 0 }.verticalScroll(rememberScrollState())) { WaitingCardView(session, changes.device, card, remember { CardInputs() }) }
            } else Sentence(if (answered) "Working…" else step.text)
        }
        Changes.Step.Works -> Sentence("Working…")
    }
}

@Composable
private fun Idle(changes: Changes) {
    val view = changes.view ?: return
    if (changes.files.isNotEmpty()) {
        var field by rememberField(changes.message)
        WellField(field, "Commit message", maxLines = 4) {
            field = it
            changes.message = it.text
        }
        Buttons {
            // A merge in progress isn't ended by restoring files.
            AitvarasButton("Discard…", kind = ButtonKind.Destructive, enabled = !changes.conflicts) { changes.step = Changes.Step.AsksDiscard }
            AitvarasButton("Commit", kind = ButtonKind.Primary, enabled = !changes.conflicts && changes.message.isNotBlank(), onClick = changes::commit)
        }
        return
    }
    if (!changes.unpushed && !changes.offersRequest) return
    if (changes.unpushed) {
        val refusal = view.pushRefusal
        if (refusal != null) Sentence(refusal) else if (view.ahead > 0u) Sentence(if (view.ahead == 1u) "1 commit to push" else "${view.ahead} commits to push")
    }
    Buttons {
        if (changes.unpushed) AitvarasButton("Push…", kind = if (changes.offersRequest) ButtonKind.Secondary else ButtonKind.Primary, enabled = view.pushRefusal == null, onClick = changes::push)
        if (changes.offersRequest) AitvarasButton("Create Pull Request…", kind = ButtonKind.Primary, onClick = changes::prepareRequest)
    }
}

/** The pull request, checked before its card. */
@Composable
private fun RequestForm(draft: PullRequestDraft, cancel: () -> Unit, create: (PullRequestDraft) -> Unit) = Column(
    Modifier.cardRoom { 0 }.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(T.Space.sm),
) {
    var title by remember { mutableStateOf(TextFieldValue(draft.title)) }
    var description by remember { mutableStateOf(TextFieldValue(draft.description)) }
    var base by remember { mutableStateOf(TextFieldValue(draft.base)) }
    var early by remember { mutableStateOf(draft.draft) }
    Text("Create a pull request", Modifier.semantics { heading() }, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
    WellField(title, "Title", maxLines = 3) { title = it }
    WellField(description, "Description", lines = 3, maxLines = 6) { description = it }
    WellField(base, "Into branch") { base = it }
    SwitchRow("Draft", "From ${draft.head}", early) { early = it }
    Buttons {
        AitvarasButton("Cancel", onClick = cancel)
        AitvarasButton("Create…", kind = ButtonKind.Primary, enabled = title.text.isNotBlank() && base.text.isNotBlank()) {
            create(draft.copy(title = title.text, description = description.text, base = base.text, draft = early))
        }
    }
}

@Composable
private fun Sentence(text: String) = Text(text, Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }, color = T.Color.Text.secondary(), style = TypeRole.Body.style())

@Composable
private fun Buttons(content: @Composable () -> Unit) =
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(T.Space.sm, Alignment.End)) { content() }
