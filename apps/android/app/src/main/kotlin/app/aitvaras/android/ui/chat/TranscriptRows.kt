package app.aitvaras.android.ui.chat

import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.offset
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import app.aitvaras.android.session.MemoryWords
import app.aitvaras.android.session.ToolNames
import app.aitvaras.android.session.clock
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.LineButton
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.HandedWords
import app.aitvaras.android.session.Explain
import app.aitvaras.android.session.Explained
import app.aitvaras.android.session.Explaining
import app.aitvaras.android.session.PanelMemory
import app.aitvaras.android.session.PictureOffer
import app.aitvaras.android.session.RunOffer
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.scrollsSideways
import app.aitvaras.android.ui.settings.status
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.ImageSource
import uniffi.aitvaras_viewmodels.MarkerTone
import uniffi.aitvaras_viewmodels.MemoryLineKind
import uniffi.aitvaras_viewmodels.MemoryLineView
import uniffi.aitvaras_viewmodels.MemoryRefView
import uniffi.aitvaras_viewmodels.MemoryRow
import uniffi.aitvaras_viewmodels.MemoryStateView
import uniffi.aitvaras_viewmodels.MemoryUndoView
import uniffi.aitvaras_viewmodels.ProposalAnswer
import uniffi.aitvaras_viewmodels.ProposalLineView
import uniffi.aitvaras_viewmodels.QuestionAnswer
import uniffi.aitvaras_viewmodels.ReviewStage
import uniffi.aitvaras_viewmodels.ReviewingView
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.SettledMark
import uniffi.aitvaras_viewmodels.SettledView
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow

/** What a row's buttons do. */
interface RowActions {
    fun approve(card: String, forProject: Boolean)
    fun deny(card: String)
    fun answerPlan(request: String, approve: Boolean)
    fun answerQuestions(request: String, answers: List<QuestionAnswer>)
    fun cancelMessage(id: String)
    fun undoMemory(change: MemoryUndoView)
    fun openMemory()

    /** Opens a chat by its id. */
    val openChat: (String) -> Unit
    fun forgetMemory(memory: MemoryRow)
    fun editMemory(memory: MemoryRow)
    fun openFile(seq: ULong, file: AttachmentView)

    /** Lets the agent make a declined proposal once more; none in a copy. */
    val allowProposalAgain: ((id: String, revision: UInt) -> Unit)?

    /** Ends a silent turn and goes on in a new one; none in a copy. */
    val stopAndContinue: (() -> Unit)?

    /** Starts a review of what the chat changed; none in a copy. */
    val startReview: (() -> Unit)? get() = null

    /** Where the files of a copy stay; none while the chat is live. */
    val filesStayOn: String?

    /** What explains a command of the chat (D30); null where the user has it off, and in a copy. */
    fun explainCard(card: String): Explain? = null
    fun explainRow(seq: ULong): Explain? = null

    /** What runs a command the agent suggests in row [seq] (D43); none in a copy. */
    fun offer(seq: ULong, command: String): RunOffer? = null

    /** What brings a picture of row [seq] here from the device that runs the chat; none in a copy. */
    fun picture(seq: ULong, source: ImageSource.Elsewhere): PictureOffer? = null

    /** How the chat's running turn shows its panel. */
    val panels: PanelMemory
}

/** One row. [found]: Find is at it, so what it folds away shows. */
@Composable
fun TranscriptRowView(row: TranscriptRow, inputs: (String) -> CardInputs, actions: RowActions, found: Boolean = false) {
    val seq = row.seq
    when (val item = row.item) {
        is TranscriptItem.User -> UserBubble(seq, item, actions)
        is TranscriptItem.Handed -> Handed(HandedWords(item), found, actions)
        is TranscriptItem.Assistant -> MessageText({ item.answer.blocks.plainText() }) {
            MarkdownView(item.answer.blocks, if (item.commentary) T.Color.Text.secondary() else T.Color.Text.primary(), picture = { actions.picture(seq, it) }) { actions.offer(seq, it) }
        }
        is TranscriptItem.Tool -> {
            val (proposal, memory) = item.proposal to item.memory
            if (proposal != null) ProposalLine(proposal, actions, found) else if (memory != null) MemoryLine(memory, actions)
            else ToolRow(item, found, inputs("row $seq").explaining, if (RequestContent.runsCommand(item.name)) actions.explainRow(seq) else null)
        }
        is TranscriptItem.Conversation -> Opens(R.drawable.sym_chat_bubble, item.summary, found, also = { item.subchat?.let { id -> LineButton("Open") { actions.openChat(id) } } }) {
            Text(item.detail, color = T.Color.Text.primary(), style = chatText())
            if (item.cancellable) LineButton("Cancel message") { actions.cancelMessage(item.id) }
        }
        is TranscriptItem.Command -> Terminal(item.command, item.output, found)
        is TranscriptItem.Approval -> Approval(item, inputs, actions)
        is TranscriptItem.Plan -> {
            val plan = @Composable { SelectionContainer { MarkdownView(item.plan.blocks, T.Color.Text.primary(), picture = { actions.picture(seq, it) }) } }
            if (item.actionable) AskCard(
                R.drawable.sym_checklist, "Plan", null, CardTone.NeedsYou,
                listOf(
                    CardButton("Keep planning", ButtonKind.Secondary) { actions.answerPlan(item.request, false) },
                    CardButton("Approve plan", ButtonKind.Primary) { actions.answerPlan(item.request, true) },
                ),
                inputs(item.request),
            ) { plan() } else Opens(resolvedGlyph(item.answered, item.settled), resolvedLine(item.answered, item.settled, "plan"), found, content = plan)
        }
        is TranscriptItem.Questions -> Questions(item, inputs(item.request), actions)
        is TranscriptItem.Marker -> when (item.tone) {
            MarkerTone.INFO -> QuietLine(R.drawable.sym_info, item.text, wraps = true)
            MarkerTone.WARNING -> QuietLine(R.drawable.sym_pause, item.text, wraps = true, tint = T.Color.State.stopped())
            MarkerTone.ERROR -> QuietLine(R.drawable.sym_error, item.text, wraps = true, tint = T.Color.State.failed())
        }
        is TranscriptItem.CaughtUp -> Opens(R.drawable.sym_swap_horiz, item.text, found) {
            SelectionContainer { Text(item.handover, color = T.Color.Text.secondary(), style = monoText()) }
        }
    }
}

/** What the user didn't type: another chat's agent or Aitvaras wrote it, so it has no bubble. */
@Composable
private fun Handed(words: HandedWords, found: Boolean, actions: RowActions) {
    val symbol = if (words.opens == null && words.open.size == 1) R.drawable.sym_info else R.drawable.sym_chat_bubble
    Opens(symbol, words.row, found, also = { words.opens?.let { id -> LineButton("Open") { actions.openChat(id) } } }, note = words.note) {
        SelectionContainer {
            Column(verticalArrangement = Arrangement.spacedBy(T.Space.s)) {
                for ((title, text) in words.open) {
                    if (title.isNotEmpty()) Text(title, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                    Text(text, color = if (title.isEmpty()) T.Color.Text.primary() else T.Color.Text.secondary(), style = chatText())
                }
            }
        }
    }
}

@Composable
private fun UserBubble(seq: ULong, item: TranscriptItem.User, actions: RowActions) {
    BoxWithConstraints(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Column(
            Modifier.widthIn(max = maxWidth * 0.86f).clip(RoundedCornerShape(T.Radius.lgTouch)).background(T.Color.Surface.userBubble())
                .padding(horizontal = T.Space.lg, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(T.Space.s),
        ) {
            for (file in item.attachments) {
                val away = actions.filesStayOn
                FileChip(
                    file.name, away?.let { "On $it" } ?: fileDetail(file), fileSymbol(file.kind),
                    open = if (away == null) ({ actions.openFile(seq, file) }) else null,
                )
            }
            if (item.text.isNotEmpty() || item.attachments.isEmpty()) {
                MessageText({ item.text }) {
                    Text(item.text, color = if (item.accepted) T.Color.Text.primary() else T.Color.Text.secondary(), style = chatText())
                }
            }
            if (item.intoTurn) Text("Delivered", color = T.Color.Text.tertiary(), style = TypeRole.Caption.style())
        }
    }
}

@Composable
private fun Approval(item: TranscriptItem.Approval, inputs: (String) -> CardInputs, actions: RowActions) {
    val reviewing = item.reviewing
    if (reviewing != null && !item.answered && !item.actionable) {
        Column {
            Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
                StateDot(DotState.Running)
                ToolText(item.label ?: ToolNames.plain(item.tool), item.summary.ifEmpty { item.tool }, Modifier.weight(1f))
            }
            Text(reviewText("Reviewing", reviewing), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            Warnings(item.warnings)
        }
        return
    }
    val card = item.cardId
    if (!item.actionable || card == null) {
        Resolved(item.answered, item.settled, RequestContent.visible(listOfNotNull(item.label, if (item.label == null) item.summary.ifEmpty { item.tool } else item.summary).filter { it.isNotEmpty() }.joinToString(": ")))
        return
    }
    val request = RequestContent.of(item.tool, item.summary, item.detail, item.warnings, item.blocked, title = item.label).copy(unreviewed = item.unreviewed)
        .allowing(item.alwaysCommand)
    // By the card: an agent's own number for a request comes again in its next process.
    RequestCard(request, null, item.canAllowForProject, inputs(card), explain = actions.explainCard(card), deny = { actions.deny(card) }, approve = { actions.approve(card, it) })
}

/** A tool the agent wants to use, in the chat and on the Activity screen. */
@Composable
fun RequestCard(
    request: RequestContent, place: String?, forProject: Boolean, inputs: CardInputs, conversation: Boolean = false, forChat: Boolean = false, open: (() -> Unit)? = null,
    /** The answers on a card for servers, by their names: only look, look and change, and whether the project's chats get it, too. */
    approveServers: (List<String>, List<String>, Boolean) -> Unit = { _, _, _ -> },
    explain: Explain? = null, deny: () -> Unit, approve: (Boolean) -> Unit,
) {
    val asks = explain.takeIf { request.command != null }
    // The card is there already: it never waits for this. A failed one is tried again on Explain only.
    LaunchedEffect(inputs, asks != null) { if (inputs.explaining.state == Explained.None) asks?.invoke(inputs.explaining) }
    val words = request.head(if (asks == null) null else inputs.explaining.state, inputs.showsAll)
    AskCard(
    request.symbol, request.title, listOfNotNull(request.reason, place).joinToString(". "),
    if (request.risky) CardTone.Risk else CardTone.NeedsYou,
    serverButtons(request.server, inputs.servers, deny, { approve(false) }, approveServers) ?: buildList {
        // Letting two chats talk is another question than running a tool.
        if (forProject) add(CardButton(if (conversation) "Allow across project" else request.always, ButtonKind.Plain) { approve(true) })
        add(CardButton("Deny", ButtonKind.Secondary) { deny() })
        // Never "once" where the answer holds for longer.
        add(CardButton(if (forChat) "Allow in this chat" else if (conversation) "Allow between chats" else "Allow once", ButtonKind.Primary) { approve(false) })
    },
    inputs, open = open, words = words, ready = request.server?.asks.orEmpty().let { it.isEmpty() || inputs.servers.any(it) },
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            RequestBody(request, inputs.showsAll, if (words.retries && asks != null) ({ asks(inputs.explaining) }) else null) { inputs.showsAll = !inputs.showsAll }
            request.server?.let { ServerChoices(it, inputs.servers) }
        }
    }
}

/** "Reviewing, quick check 0:03", counting up. */
@Composable
fun reviewText(what: String, reviewing: ReviewingView): String {
    val stage = when (reviewing.stage) {
        ReviewStage.QUICK -> "quick check"
        ReviewStage.REASONED -> "taking a closer look"
    }
    return "$what, $stage  ${clock(secondsNow(true) - reviewing.startedMs.toLong())}"
}

@Composable
private fun Questions(item: TranscriptItem.Questions, inputs: CardInputs, actions: RowActions) {
    if (!item.actionable) {
        Resolved(item.answered, item.settled, item.questions.joinToString("; ") { it.prompt })
        return
    }
    AskCard(
        R.drawable.sym_help, item.questions.singleOrNull()?.prompt ?: "${item.questions.size} questions", null, CardTone.NeedsYou,
        listOf(CardButton("Answer", ButtonKind.Primary) { actions.answerQuestions(item.request, inputs.answers(item.questions)) }),
        inputs, ready = inputs.isComplete(item.questions),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(T.Space.lg)) {
            for (question in item.questions) QuestionBody(question, item.questions.size > 1, inputs)
        }
    }
}

/** What became of a card: "Allowed on Phone: npm test". A device before this version says only that it was answered. */
@Composable
private fun Resolved(answered: Boolean, settled: SettledView?, what: String) = QuietLine(resolvedGlyph(answered, settled), resolvedLine(answered, settled, what), wraps = true)

private fun resolvedGlyph(answered: Boolean, settled: SettledView?) = when (settled?.mark ?: if (answered) SettledMark.YES else SettledMark.GONE) {
    SettledMark.YES -> R.drawable.sym_check
    SettledMark.NO -> R.drawable.sym_close
    SettledMark.GONE -> R.drawable.sym_schedule
}

private fun resolvedLine(answered: Boolean, settled: SettledView?, what: String) = "${settled?.words ?: if (answered) "Answered" else "No longer waiting"}: $what"

/** One quiet row: a glyph and secondary text (transcript-and-cards.md, "Quiet rows"). */
@Composable
fun QuietLine(
    @DrawableRes symbol: Int, text: String, wraps: Boolean = false, tint: Color = T.Color.Text.secondary(),
    trailing: (@Composable () -> Unit)? = null,
) {
    Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = if (wraps) Alignment.Top else Alignment.CenterVertically) {
        Symbol(symbol, Modifier.padding(top = if (wraps) 1.dp else 0.dp), tint = tint, size = 15.dp)
        Text(
            text, Modifier.weight(1f, fill = trailing == null), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            maxLines = if (wraps) Int.MAX_VALUE else 1, overflow = TextOverflow.Ellipsis,
        )
        trailing?.invoke()
    }
}

/** Where a quiet line's text starts. */
internal val INDENT = 15.dp + T.Space.sm

/** A quiet line whose content shows on Show. */
@Composable
private fun Opens(@DrawableRes symbol: Int, text: String, found: Boolean, also: @Composable () -> Unit = {}, note: String? = null, content: @Composable () -> Unit) {
    var open by rememberOpen(found)
    Column {
        QuietLine(symbol, text) {
            LineButton(if (open) "Hide" else "Show") { open = !open }
            also()
        }
        if (note != null) Text(note, Modifier.padding(start = INDENT), color = T.Color.Text.tertiary(), style = TypeRole.Caption.style())
        if (open) Column(Modifier.padding(start = INDENT)) { content() }
    }
}

/** Whether a row shows what it folds away: when the user opens it, or Find comes to it. */
@Composable
private fun rememberOpen(found: Boolean): MutableState<Boolean> {
    val open = rememberSaveable { mutableStateOf(found) }
    LaunchedEffect(found) { if (found) open.value = true }
    return open
}

/** The newest [most] lines of what a command printed: how it ended counts. */
private fun lastLines(output: String, most: Int = MOST_LINES - 1): String {
    val lines = output.removeSuffix("\n").split("\n")
    return if (lines.size <= most) lines.joinToString("\n") else "…\n" + lines.takeLast(most).joinToString("\n")
}

private const val LINES = 12

/** What the user ran themself. A long output shows its end until it is opened. */
@Composable
private fun Terminal(line: String, output: String, found: Boolean) {
    var open by rememberOpen(found)
    val all = lastLines(output)
    val end = lastLines(output, LINES)
    Column {
        SelectionContainer {
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch)).background(terminalGround()).scrollsSideways().padding(horizontal = 14.dp, vertical = T.Space.md),
            ) {
                Text(command(line), style = monoText(CODE), softWrap = false)
                if (output.isNotEmpty()) Text(if (open) all else end, color = T.Color.Text.terminal(), style = monoText(CODE), softWrap = false)
            }
        }
        if (end != all) LineButton(if (open) "Show less" else "Show all") { open = !open }
    }
}

@Composable
internal fun ToolRow(item: TranscriptItem.Tool, found: Boolean = false, explaining: Explaining = Explaining(), explain: Explain? = null) {
    var open by rememberOpen(found)
    val opens = item.output.isNotEmpty() || !item.reason.isNullOrEmpty() || explain != null
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch)).background(T.Color.Surface.code()).padding(horizontal = T.Space.md, vertical = T.Space.xs),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) { ToolLine(item.name, item.summary, item.state, item.label) }
            if (opens) LineButton(if (open) "Hide" else "Show") { open = !open }
        }
        Warnings(item.warnings)
        // Never behind Show: the call already ran, and this is the only sign of it.
        item.flagged?.let { RiskMark(R.drawable.sym_gpp_maybe, "The reviewer would have stopped this: $it") }
        if (open) {
            item.reason?.takeIf { it.isNotEmpty() }?.let { Text(it, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
            if (item.output.isNotEmpty()) SelectionContainer { CodeBlock(lastLines((if (item.outputCut) "…\n" else "") + item.output), color = T.Color.Text.secondary()) }
            explain?.let { ExplainBlock(explaining, it) }
        }
    }
}

@Composable
internal fun Warnings(warnings: List<String>) {
    if (warnings.isEmpty()) return
    val text = warnings.joinToString(", ")
    RiskMark(R.drawable.sym_gpp_maybe, text, "Careful: $text")
}

/** A tool call in one line, with its one status (S2). */
@Composable
fun ToolLine(name: String, summary: String, state: ToolRowState, label: String? = null) {
    Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically, modifier = Modifier.heightIn(min = T.Space.s2xl)) {
        if (state == ToolRowState.RUNNING) {
            Box(Modifier.size(T.Icon.frameMd), contentAlignment = Alignment.Center) { StateDot(DotState.Running) }
        } else {
            Symbol(toolSymbol(name), tint = T.Color.Text.secondary(), size = T.Icon.frameMd)
        }
        ToolText(label ?: ToolNames.plain(name), summary, Modifier.weight(1f))
        val status = when (state) {
            ToolRowState.RUNNING, ToolRowState.SUCCEEDED -> null
            ToolRowState.WAITING_FOR_APPROVAL -> "Waiting for you"
            ToolRowState.FAILED -> "Failed"
            ToolRowState.DENIED -> "Denied"
            ToolRowState.NOT_RUN -> "Not run"
        }
        if (status != null) {
            Text(status, color = if (state == ToolRowState.FAILED) T.Color.Accent.destructive() else T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
}

@Composable
private fun ToolText(name: String, target: String, modifier: Modifier = Modifier) = Text(
    buildAnnotatedString {
        withStyle(SpanStyle(color = T.Color.Text.primary(), fontWeight = T.FontWeight.medium)) { append(name) }
        withStyle(SpanStyle(color = T.Color.Text.secondary(), fontFamily = FontFamily.Monospace)) { append("  $target") }
    },
    modifier, maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(),
)

@DrawableRes
fun toolSymbol(name: String): Int = when (name.lowercase().removePrefix("mcp__aitvaras__")) {
    "bash", "shell", "bashoutput", "killshell", "worktree_setup" -> R.drawable.sym_terminal
    "read", "notebookread" -> R.drawable.sym_description
    "edit", "multiedit", "write", "notebookedit" -> R.drawable.sym_edit
    "grep", "glob", "ls", "toolsearch" -> R.drawable.sym_search
    "webfetch", "websearch", "web_search", "aitvaras_web_search", "aitvaras_open_page" -> R.drawable.sym_language
    "task", "agent" -> R.drawable.sym_group
    "todowrite" -> R.drawable.sym_checklist
    else -> R.drawable.sym_extension
}

/** What became of a proposal, or why a call for one was refused. */
fun proposalAnswer(proposal: ProposalLineView) = when {
    proposal.refused && proposal.byParent -> "The parent chat rejected this earlier"
    proposal.refused -> "You rejected this earlier in this chat"
    proposal.answer == ProposalAnswer.WAITING -> "Proposed"
    proposal.answer == ProposalAnswer.REJECTED -> if (proposal.byParent) "The parent chat declined" else "You declined"
    proposal.turnedDown -> "You declined a part"
    else -> "You accepted"
}

/** A configuration proposal in the turn's details: what became of it, and what it wanted to change on Show. */
@Composable
private fun ProposalLine(proposal: ProposalLineView, actions: RowActions, found: Boolean) {
    val line = "${proposalAnswer(proposal)}: " + proposal.changes.joinToString(", ") { it.label }.ifEmpty { "configuration changes" }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
        if (proposal.changes.isEmpty()) QuietLine(R.drawable.sym_tune, line, wraps = true)
        else Opens(R.drawable.sym_tune, line, found) {
            for (change in proposal.changes) Text(
                "${change.label}\nBefore: ${change.before}\nAfter: ${change.after}", Modifier.padding(bottom = T.Space.s), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            )
        }
        val allow = actions.allowProposalAgain
        if (!proposal.turnedDown) return@Column
        if (proposal.mayRepeat) Text("The agent can propose this again.", Modifier.padding(start = INDENT), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        else if (allow != null) AitvarasButton("Allow Again", Modifier.padding(start = INDENT), small = true) { allow(proposal.id, proposal.revision) }
    }
}

/** The words of a memory line (D20). An erased memory reads "Erased". */
fun memoryWords(memory: MemoryLineView): String {
    fun title(reference: MemoryRefView?) = if (reference == null) "a sensitive memory" else reference.title ?: "Erased"
    val first = memory.memories.firstOrNull()
    return when (memory.kind) {
        MemoryLineKind.SAVED -> "Saved: ${title(first)}"
        MemoryLineKind.CHANGED -> "Changed: ${title(first)}"
        MemoryLineKind.TRASHED -> "Moved to trash: ${title(first)}"
        MemoryLineKind.FOUND -> when (memory.memories.size) {
            0 -> "Recalled no memories"
            1 -> "Recalled: ${title(first)}"
            else -> "Recalled ${memory.memories.size} memories"
        }
    }
}

@Composable
private fun MemoryLine(memory: MemoryLineView, actions: RowActions) {
    val symbol = when (memory.kind) {
        MemoryLineKind.SAVED -> R.drawable.sym_lightbulb
        MemoryLineKind.CHANGED -> R.drawable.sym_edit
        MemoryLineKind.TRASHED -> R.drawable.sym_delete
        MemoryLineKind.FOUND -> R.drawable.sym_search
    }
    val undo = memory.undo
    val details = memory.details
    val shape = RoundedCornerShape(T.Radius.lgTouch)
    val card = if (details == null) Modifier else Modifier.fillMaxWidth().clip(shape).background(T.Color.Surface.card()).padding(horizontal = T.Space.lg, vertical = T.Space.md)
    Column(card) {
        QuietLine(symbol, memoryWords(memory)) {
            when {
                undo != null && details == null -> LineButton("Undo") { actions.undoMemory(undo) }
                memory.undone -> Text("Undone", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                memory.kind == MemoryLineKind.FOUND && memory.memories.isNotEmpty() -> LineButton("Show") { actions.openMemory() }
                memory.alwaysKnown -> Text("Always known", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
        }
        if (details != null) {
            Text(details.text, Modifier.padding(top = T.Space.xs), color = T.Color.Text.primary(), style = chatText())
            Text(MemoryWords.source(details.source) + if (details.alwaysKnown) ", always known" else "", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            val kept = details.state !is MemoryStateView.Trashed
            if (kept || undo != null) FlowRow(Modifier.offset(x = -T.Space.sm)) {
                if (kept) LineButton("Forget") { actions.forgetMemory(details) }
                if (kept) LineButton("Edit") { actions.editMemory(details) }
                if (undo != null) LineButton("Undo") { actions.undoMemory(undo) }
            }
        }
        for (replacement in memory.replacements) {
            QuietLine(R.drawable.sym_delete, "Moved to trash: ${replacement.memory.title ?: "Erased"}") {
                val change = replacement.undo
                if (change != null) LineButton("Undo") { actions.undoMemory(change) }
                if (replacement.undone) Text("Undone", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
        }
    }
}
