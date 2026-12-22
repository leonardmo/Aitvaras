package app.aitvaras.android.ui.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.Dp
import app.aitvaras.android.R
import app.aitvaras.android.session.Approvals
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.activity.WaitingCardView
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.HandoverChoice
import uniffi.aitvaras_viewmodels.HandoverView
import uniffi.aitvaras_viewmodels.ProposalCredential
import uniffi.aitvaras_viewmodels.ProposalFieldView
import uniffi.aitvaras_viewmodels.ProposalServerView
import uniffi.aitvaras_viewmodels.ProposalToolChoice
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.ToolMarkKind
import uniffi.aitvaras_viewmodels.TurnAction
import uniffi.aitvaras_viewmodels.WorkerCard
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.WorkerEdit
import uniffi.aitvaras_viewmodels.WorkerState

/**
 * What the chat waits for apart from its transcript: a worker to start,
 * configuration changes, Aitvaras's own tools, a catch-up over budget. They scroll in [height], so
 * the composer stays reachable.
 */
@Composable
fun DecisionCards(session: Session, device: PairedDevice, chat: String, transcript: Transcript, height: Dp) {
    val live = transcript.live
    val core = device.core
    val overBudget = live?.handover?.takeIf { it.card != null }
    // Another chat's worker is decided there.
    val worker = live?.worker?.takeIf { it.creator == chat }
    val waiting = Approvals.outsideTranscript(device.approvals.rows, chat, transcript.rows)
    val proposals = live?.proposals.orEmpty()
    if (worker == null && proposals.isEmpty() && waiting.isEmpty() && overBudget == null) return
    Column(
        Modifier.fillMaxWidth().heightIn(max = height).verticalScroll(rememberScrollState()).padding(horizontal = T.Space.sm, vertical = T.Space.xs),
        verticalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        if (worker != null) key(worker.id) { WorkerStart(worker) { session.act { core.decideWorker(worker.creator, worker.id, it) } } }
        for (proposal in proposals) key(proposal.id, proposal.revision) { Proposal(session, core, proposal) }
        for (card in waiting) key(card.id) { WaitingCardView(session, device, card, remember { CardInputs() }) }
        if (live != null) overBudget?.let { Handover(it) { choice -> session.answerHandover(device, chat, live, choice) } }
    }
}

object WorkerWords {
    fun title(state: WorkerState) = when (state) {
        WorkerState.DRAFT -> "Start an independent worker?"
        WorkerState.WAITING -> "Waiting for the worker device"
        WorkerState.STARTING -> "Starting worker…"
        WorkerState.STARTED -> "Worker started"
        WorkerState.FAILED -> "Worker unavailable. Ask for a new proposal."
    }

    /** "Codex gpt-5 High on Server (offline)". Devices with the same name get the start of their id. */
    fun choice(choice: WorkerChoice, among: List<WorkerChoice>): String {
        val effort = if (choice.effort.isEmpty()) "" else " " + choice.effort.replaceFirstChar { it.uppercase() }
        return "${choice.agent.title} ${choice.model}$effort on ${device(choice, among)}" + if (choice.online) "" else " (offline)"
    }

    private fun device(choice: WorkerChoice, among: List<WorkerChoice>): String {
        val others = among.filter { it.name == choice.name && it.device != choice.device }
        if (others.isEmpty()) return choice.name
        var length = 6
        while (length < choice.device.length && others.any { it.device.take(length) == choice.device.take(length) }) length++
        return "${choice.name} (${choice.device.take(length)})"
    }
}

/** The draft stays editable until the owner starts exactly this. */
@Composable
private fun WorkerStart(card: WorkerCard, decide: (WorkerEdit?) -> Unit) {
    var edit by remember { mutableStateOf(card.edit) }
    var choosing by remember { mutableStateOf(false) }
    val inputs = remember(card.state) { CardInputs() }
    val choice = card.choices.getOrNull(edit.choice.toInt())
    val draft = card.state == WorkerState.DRAFT
    val done = card.state == WorkerState.STARTED || card.state == WorkerState.FAILED
    AskCard(
        R.drawable.sym_group, WorkerWords.title(card.state), if (draft) card.reason else choice?.let { WorkerWords.choice(it, card.choices) },
        if (draft) CardTone.NeedsYou else CardTone.Quiet,
        listOfNotNull(
            if (card.state == WorkerState.STARTING) null else CardButton(if (done) "Dismiss" else "Cancel", ButtonKind.Secondary) { decide(null) },
            if (draft && choice != null && edit.brief.isNotBlank()) CardButton("Start", ButtonKind.Primary) { decide(edit) } else null,
        ),
        inputs,
        body = if (!draft) null else ({
            Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
                OutlinedTextField(edit.brief, { edit = edit.copy(brief = it) }, Modifier.fillMaxWidth(), label = { Text("Worker brief") }, minLines = 2, maxLines = 6)
                ListRow("Run on", choice?.let { WorkerWords.choice(it, card.choices) } ?: "None", onClick = { choosing = true })
                if (card.allowAuto) SwitchRow("Auto permissions", "Off: it asks you each time.", edit.mode == ChatMode.AUTO) {
                    edit = edit.copy(mode = if (it) ChatMode.AUTO else ChatMode.ASK)
                }
                if (choice?.worktrees == true) SwitchRow("Own worktree", "", edit.worktree) { edit = edit.copy(worktree = it) }
                Text("Start connects this chat and the worker for two-way messages.", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
        }),
    )
    if (choosing) Sheet("Run on", { choosing = false }) {
        OptionList(card.choices.mapIndexed { i, one -> Option(i.toUInt(), WorkerWords.choice(one, card.choices)) }, edit.choice) {
            edit = edit.copy(choice = it, worktree = edit.worktree && card.choices[it.toInt()].worktrees)
            choosing = false
        }
    }
}

/** A change to settings, servers or permissions an agent asks for (D16). Nothing changes before Approve. */
@Composable
private fun Proposal(session: Session, core: RemoteCore, proposal: ProposalView) {
    // Secrets: only here, until they are sent or the card changes.
    val credentials = remember(proposal.status) { mutableStateMapOf<ProposalFieldView, String>() }
    val inputs = remember(proposal.status) { CardInputs() }
    val pending = proposal.status == "pending"
    fun decide(approve: Boolean) = session.act {
        val fields = if (approve) credentials.map { ProposalCredential(it.key.server, it.key.field, it.value) } else emptyList()
        core.decideProposal(proposal.id, proposal.revision, approve, fields)
        credentials.clear()
    }
    AskCard(
        R.drawable.sym_tune,
        when (proposal.status) {
            "approved" -> "Configuration proposal approved"
            "rejected" -> "Configuration proposal rejected"
            else -> "Review configuration changes"
        },
        when {
            pending && proposal.revision > 1u -> "The previous values changed. Review this updated proposal."
            proposal.status == "rejected" && proposal.mayRepeat -> "The agent can draft this proposal again."
            else -> null
        },
        if (pending) CardTone.NeedsYou else CardTone.Quiet,
        when {
            pending -> listOf(
                CardButton("Reject", ButtonKind.Secondary, needsReady = false) { decide(false) },
                CardButton("Approve", ButtonKind.Primary) { decide(true) },
            )
            proposal.status == "rejected" && !proposal.mayRepeat ->
                listOf(CardButton("Allow Proposal Again", ButtonKind.Secondary) { session.act { core.allowProposalAgain(proposal.id, proposal.revision) } })
            else -> emptyList()
        },
        inputs,
        ready = !pending || proposal.fields.none { credentials[it].isNullOrEmpty() },
        body = {
            Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
                for (change in proposal.changes) Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
                    Text(change.label, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
                    Text("Before ${change.before}", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
                    SelectionContainer { Text("After ${change.after}", color = T.Color.Text.primary(), style = TypeRole.Body.style()) }
                    change.warning?.let { RiskLine(R.drawable.sym_warning, it, "Careful: $it") }
                }
                for (server in proposal.servers) key(server.id, server.status) { ServerReview(session, core, proposal.id, server) }
                if (pending) for (field in proposal.fields) OutlinedTextField(
                    credentials[field].orEmpty(), { credentials[field] = it }, Modifier.fillMaxWidth(), singleLine = true,
                    label = { Text("${field.server}: ${field.field}") }, visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
                )
            }
        },
    )
}

@Composable
private fun ServerReview(session: Session, core: RemoteCore, proposal: String, server: ProposalServerView) {
    val marks = remember { mutableStateMapOf<String, ToolMarkKind>() }
    var choosing by remember { mutableStateOf<String?>(null) }
    var working by remember { mutableStateOf(false) }
    fun submit(picks: List<ProposalToolChoice>?) {
        working = true
        session.act {
            try {
                core.reviewProposalServer(proposal, server.id, picks)
            } finally {
                working = false
            }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
        Text(server.name, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
        when (server.status) {
            "enabled" -> QuietLine(R.drawable.sym_check_circle, "Server is on")
            "ready" -> {
                if (server.tools.isEmpty()) Text("The server connected and reported no tools.", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                for (tool in server.tools) ListRow(tool.tool, ToolMarks.title(marks[tool.tool] ?: tool.mark), onClick = { choosing = tool.tool })
                AitvarasButton("Turn On Server", kind = ButtonKind.Primary, enabled = !working) {
                    submit(marks.map { ProposalToolChoice(it.key, ToolMarks.risk(it.value)) })
                }
            }
            else -> {
                Text(
                    if (server.status == "failed") "Connection check failed." else "Waiting for a connection check.",
                    color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
                )
                AitvarasButton("Check Connection", enabled = !working) { submit(null) }
            }
        }
    }
    val tool = server.tools.firstOrNull { it.tool == choosing } ?: return
    Sheet(tool.tool, { choosing = null }) {
        OptionList(ToolMarks.allowed(tool.mark).map { Option(it, ToolMarks.title(it)) }, marks[tool.tool] ?: tool.mark) {
            marks[tool.tool] = it
            choosing = null
        }
    }
}

object ToolMarks {
    fun title(mark: ToolMarkKind) = when (mark) {
        ToolMarkKind.READ -> "Read"
        ToolMarkKind.CHANGE -> "Change"
        ToolMarkKind.CRITICAL -> "Critical"
    }

    fun risk(mark: ToolMarkKind) = when (mark) {
        ToolMarkKind.READ -> "read"
        ToolMarkKind.CHANGE -> "reversibleWrite"
        ToolMarkKind.CRITICAL -> "confirmable"
    }

    /** A tool can be marked stricter than it says, never looser. */
    fun allowed(reported: ToolMarkKind) = when (reported) {
        ToolMarkKind.READ -> listOf(ToolMarkKind.READ, ToolMarkKind.CHANGE, ToolMarkKind.CRITICAL)
        ToolMarkKind.CHANGE -> listOf(ToolMarkKind.CHANGE, ToolMarkKind.CRITICAL)
        ToolMarkKind.CRITICAL -> listOf(ToolMarkKind.CRITICAL)
    }
}

object HandoverWords {
    fun line(handover: HandoverView): String {
        val line = "${handover.to.title} catches up on ${messages(handover)} (about ${tokens(handover.tokens)} tokens) with your next message"
        return if (handover.overBudget) "$line, more than it takes at once" else line
    }

    fun title(handover: HandoverView) = "${handover.to.title} hasn't seen ${messages(handover)} (about ${tokens(handover.tokens)} tokens), " +
        "more than the ${tokens(handover.budget)} it takes at once."

    /** "80k", "900". */
    fun tokens(count: ULong) = if (count >= 1000u) "${(count + 500u) / 1000u}k" else "$count"

    private fun messages(handover: HandoverView) = if (handover.messages == 1uL) "1 message" else "${handover.messages} messages"
}

/** The message waits for the user's choice (transcript-and-cards.md, "Catch-up over budget"). */
@Composable
private fun Handover(handover: HandoverView, answer: (HandoverChoice) -> Unit) {
    val card = handover.card ?: return
    val from = handover.from.title
    val inputs = remember(card) { CardInputs() }
    AskCard(
        R.drawable.sym_swap_horiz, "Catch-up over budget", HandoverWords.title(handover), CardTone.NeedsYou,
        listOfNotNull(
            CardButton("Cancel", ButtonKind.Plain) { answer(HandoverChoice.CANCEL) },
            CardButton("Shorten", ButtonKind.Secondary) { answer(HandoverChoice.SHORTEN) },
            if (handover.everything) CardButton("Send everything", ButtonKind.Secondary) { answer(HandoverChoice.EVERYTHING) } else null,
            if (card.summarizeBlocked == null) CardButton("Summarize with $from", ButtonKind.Primary) { answer(HandoverChoice.SUMMARIZE) } else null,
        ),
        inputs, ready = !card.summarizing,
        body = {
            Text(
                when {
                    card.summarizing -> "$from is writing the summary…"
                    card.failed != null -> "The summary didn't arrive: ${card.failed}"
                    card.summarizeBlocked != null -> card.summarizeBlocked!!
                    else -> "Shorten keeps the first and the newest messages. Or $from writes a summary first."
                },
                color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            )
        },
    )
}
