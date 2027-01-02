package app.aitvaras.android.ui.chat

import androidx.compose.ui.semantics.selected
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.OutdatedAgent
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.Chip
import app.aitvaras.android.session.SubchatStart
import app.aitvaras.android.session.SubchatCard
import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.StartOffer
import app.aitvaras.android.session.StartPicks
import app.aitvaras.android.session.PlacedSubchat
import androidx.compose.runtime.CompositionLocalProvider
import app.aitvaras.android.session.cardCount
import app.aitvaras.android.session.waits
import uniffi.aitvaras_viewmodels.ProposalChangeView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.Approvals
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.ContextSizes
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.session.approve
import app.aitvaras.android.session.id
import app.aitvaras.android.session.edit
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.activity.WaitingCardView
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.keepsSwipes
import app.aitvaras.android.ui.rememberField
import app.aitvaras.android.ui.settings.status
import app.aitvaras.android.ui.typing
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.HandoverChoice
import uniffi.aitvaras_viewmodels.HandoverView
import uniffi.aitvaras_viewmodels.ProposalConnectView
import uniffi.aitvaras_viewmodels.ProposalCredential
import uniffi.aitvaras_viewmodels.ProposalFieldView
import uniffi.aitvaras_viewmodels.ProposalServerView
import uniffi.aitvaras_viewmodels.ProposalToolChoice
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.ToolMarkKind
import uniffi.aitvaras_viewmodels.ToolMarkView
import uniffi.aitvaras_viewmodels.WorkerCard
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.WorkerEdit
import uniffi.aitvaras_viewmodels.WorkerState

/**
 * What the chat waits for apart from its transcript: subchats to start,
 * configuration changes, Aitvaras's own tools, what waits in its subchats, a catch-up over budget, an outdated CLI. They scroll in
 * the room they get, so the composer stays reachable.
 */
@Composable
fun DecisionCards(session: Session, device: PairedDevice, chat: String, transcript: Transcript, subchats: List<PlacedSubchat>) {
    val counted = countedBelow(device, chat, transcript, subchats)
    val above = transcript.waiting.size

    /** Its place among all cards that wait here, after those in the transcript. */
    @Composable
    fun Counted(id: String, card: @Composable () -> Unit) {
        val index = counted.indexOf(id)
        CompositionLocalProvider(LocalCardCount provides if (index < 0) null else cardCount(above + index, above + counted.size), content = card)
    }
    val live = transcript.live
    val core = device.core
    val overBudget = live?.handover?.takeIf { it.card != null }
    // Another chat's subchat is decided there.
    val starts = live?.workers.orEmpty().filter { it.creator == chat }
    val waiting = Approvals.outsideTranscript(device.waitingCards, chat, transcript.rows)
    val proposals = live?.proposals.orEmpty()
    val passedOn = SubchatCard.waiting(subchats)
    val agent = device.chat(chat)?.agent?.takeIf { it != ChatAgent.PI && device.isCurrent }
    var outdated by remember(device, agent) { mutableStateOf<OutdatedAgent?>(null) }
    // What any device offers counts: a newer model comes from there.
    LaunchedEffect(device, agent, device.details?.programs, session.devices.map { it.row.agentsReported }) {
        outdated = if (agent == null) null else runCatching { core.outdatedAgent(agent) }.getOrNull()
    }
    LaunchedEffect(device, chat, device.isCurrent) {
        // A file that can't be read is no offer.
        transcript.listedServers = if (device.isCurrent) runCatching { core.listedServers(chat) }.getOrDefault(emptyList()) else emptyList()
    }
    val listed = transcript.listedServers
    if (listed.isEmpty() && starts.isEmpty() && passedOn.isEmpty() && proposals.isEmpty() && waiting.isEmpty() && overBudget == null && outdated == null) return
    Column(
        Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = T.Space.sm),
        verticalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        for (card in starts) key(card.id) {
            Counted(card.id) {
                WorkerStart(card, session.allChats.firstOrNull { it.chat.id == card.id }?.chat?.title, { session.startsOn(device, it) }, { session.openChat(card.id) }, session.contextSizes) {
                    session.act { core.decideWorker(card.creator, card.id, it) }
                }
            }
        }
        for (proposal in proposals) key(proposal.id, proposal.revision) { Counted(proposal.id) { Proposal(session, core, proposal) } }
        for (card in waiting) key(card.id) { Counted(card.id) { WaitingCardView(session, device, card, remember { CardInputs() }) } }
        if (listed.isNotEmpty()) Counted(LISTED) {
            ListedServers(listed) { review ->
                session.act {
                    core.answerListedServers(chat, review)
                    transcript.listedServers = emptyList()
                }
            }
        }
        for (card in passedOn) key(card.id) { Counted(card.id) { FromSubchat(session, card) } }
        if (live != null) overBudget?.let { Handover(it) { choice -> session.answerHandover(device, chat, live, choice) } }
        outdated?.let { card ->
            Outdated(card) { opens ->
                if (!card.stays && agent != null) {
                    outdated = null
                    session.act(quiet = true) { core.hideOutdatedAgent(agent, card.version) }
                }
                if (opens) session.showDevice(device)
            }
        }
    }
}

private const val LISTED = "listed servers"

/** The one offer to look at the MCP servers a project lists in its `.mcp.json` (mcp-servers.md, "A project's own list"). Review only puts a card for each in the chat. */
@Composable
internal fun ListedServers(names: List<String>, answer: (review: Boolean) -> Unit) = AskCard(
    R.drawable.sym_checklist, if (names.size == 1) "This project lists an MCP server" else "This project lists ${names.size} MCP servers", names.joinToString(", "), CardTone.NeedsYou,
    listOf(CardButton("Not Now", ButtonKind.Secondary) { answer(false) }, CardButton("Review", ButtonKind.Primary) { answer(true) }),
    remember(names) { CardInputs() },
    body = { Text("They come from its .mcp.json. Nothing is added or started until you approve it, one by one.", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) },
)

/** The CLI a chat runs on is outdated (transcript-and-cards.md, "An outdated agent"). The words are the core's. */
@Composable
internal fun Outdated(card: OutdatedAgent, answer: (opens: Boolean) -> Unit) = AskCard(
    R.drawable.sym_arrow_downward, card.title, card.detail, CardTone.Quiet,
    listOfNotNull(
        if (card.stays) null else CardButton("Not now", ButtonKind.Secondary) { answer(false) },
        CardButton("Open Settings", ButtonKind.Primary) { answer(true) },
    ),
    remember(card) { CardInputs() },
)

/** The cards below the transcript that count, in their order. The catch-up belongs to the message beside it. */
internal fun countedBelow(device: PairedDevice, chat: String, transcript: Transcript, subchats: List<PlacedSubchat>): List<String> {
    val live = transcript.live
    return live?.workers.orEmpty().filter { it.creator == chat && it.state == WorkerState.DRAFT }.map { it.id } +
        live?.proposals.orEmpty().filter { it.waits }.map { it.id } + Approvals.outsideTranscript(device.waitingCards, chat, transcript.rows).map { it.id } +
        listOfNotNull(LISTED.takeIf { transcript.listedServers.isNotEmpty() }) + SubchatCard.waiting(subchats).map { it.id }
}

/** The draft stays editable until the user presses Start, which counts for this one subchat only. */
@Composable
internal fun WorkerStart(
    card: WorkerCard, subchat: String?, device: (String) -> PairedDevice?, open: () -> Unit, sizes: ContextSizes = ContextSizes(), decide: (WorkerEdit?) -> Unit,
) {
    val start = SubchatStart(card, subchat)
    if (!start.waits) return Started(card, start, device, open) { decide(null) }
    var edit by remember { mutableStateOf(card.edit) }
    val inputs = remember { CardInputs() }
    val choice = card.choices.getOrNull(edit.choice.toInt())
    val tooLong = edit.brief.encodeToByteArray().size > SubchatStart.BRIEF_BYTES
    AskCard(
        R.drawable.sym_group, start.title, card.reason, CardTone.NeedsYou,
        listOf(
            CardButton("Don't start", ButtonKind.Secondary, needsReady = false) { decide(null) },
            CardButton("Start", ButtonKind.Primary) { decide(edit) },
        ),
        inputs, ready = choice != null && edit.brief.isNotBlank() && !tooLong,
        body = {
            Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
                var brief by rememberField(edit.brief)
                WellField(brief, "What the subchat should do", lines = 2, maxLines = 10) {
                    brief = it
                    edit = edit.copy(brief = it.text)
                }
                if (choice != null) StartChips(card, choice, edit, device(choice.device), sizes) { edit = it }
                val note = when {
                    tooLong -> "This text is too long for a subchat. Shorten it to start."
                    choice?.online == false -> "${choice.name} is offline. The subchat starts when it is back."
                    else -> null
                }
                choice?.accountNote?.let { Text(it, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
                if (note != null) Text(note, color = if (tooLong) T.Color.Risk.text() else T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
        },
    )
}

private enum class Pick(val title: String) { Device("Runs on"), Mode("Permissions") }

/** The composer's settings for a subchat that waits for Start: only what the core offers for it. */
@Composable
private fun startSettings(card: WorkerCard, choice: WorkerChoice, device: PairedDevice?, sizes: ContextSizes = ContextSizes(), choose: (Int) -> Unit = {}): RunSettings {
    val accounts = device?.details?.accounts.orEmpty()
    val servers = device?.details?.modelServers
    val offer = remember(card.choices, choice.device, device, accounts, servers) {
        StartOffer.of(card.choices.filter { it.device == choice.device }, accounts, servers) { agent -> runCatching { device?.core?.agentModels(agent) }.getOrNull().orEmpty() }
    }
    val picks = StartPicks(card.choices)
    fun pick(agent: ChatAgent, model: String?, effort: String, account: String? = choice.account.takeIf { agent == choice.agent }) {
        picks.index(choice.device, agent, account, model, effort)?.let(choose)
    }
    return RunSettings(
        device, emptyList(), choice.agent, choice.model, choice.effort, ChatMode.ASK, {},
        setAgent = { pick(it, null, choice.effort) },
        setModel = { pick(choice.agent, it.id, if (choice.effort in it.efforts) choice.effort else it.defaultEffort.orEmpty()) },
        setEffort = { pick(choice.agent, choice.model, it) }, setMode = {}, onlyAgent = true,
        setLocal = { pick(ChatAgent.PI, it, "") }, local = LocalModels.of(device, choice.agent, choice.model),
        accounts = AccountChoice(offer.accounts, StartOffer.accountOf(choice, accounts), choice.accountName) { agent, account ->
            val id = account ?: agent.id
            val same = picks.index(choice.device, agent, id, choice.model, choice.effort)
            (same ?: picks.index(choice.device, agent, id, null, choice.effort))?.let(choose)
        },
        agents = offer.agents, servers = offer.servers, sizes = sizes,
    )
}

@Composable
private fun StartChips(card: WorkerCard, choice: WorkerChoice, edit: WorkerEdit, device: PairedDevice?, sizes: ContextSizes, change: (WorkerEdit) -> Unit) {
    var choosing by remember { mutableStateOf<Pick?>(null) }
    var model by remember { mutableStateOf(false) }
    val picks = remember(card.choices) { StartPicks(card.choices) }
    val close = { choosing = null }
    fun choose(index: Int) {
        change(edit.copy(choice = index.toUInt(), worktree = edit.worktree && card.choices[index].worktrees))
        close()
    }
    val settings = startSettings(card, choice, device, sizes, ::choose)

    @Composable
    fun Choice(pick: Pick, text: String, symbol: Int) = Chip(text, Modifier.semantics { contentDescription = "${pick.title}: $text" }, symbol) { choosing = pick }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(T.Space.s)) {
        Choice(Pick.Device, SubchatStart.deviceLabel(choice, card.choices), R.drawable.sym_dns)
        ModelChip(settings) { model = true }
        Choice(Pick.Mode, edit.mode.title, edit.mode.symbol)
        if (choice.worktrees) Chip("Own worktree", Modifier.semantics { selected = edit.worktree }, R.drawable.sym_fork_right, on = edit.worktree) { change(edit.copy(worktree = !edit.worktree)) }
    }
    // The composer's sheet: agent, model and effort together.
    if (model) SettingsSheet(settings, { model = false })
    val pick = choosing ?: return
    Sheet(pick.title, close) {
        when (pick) {
            Pick.Device -> OptionList(
                picks.devices.map { card.choices[it] }.map { Option(it.device, SubchatStart.deviceLabel(it, card.choices), if (it.online) "" else "Offline", R.drawable.sym_dns) }, choice.device,
            ) { choose(picks.move(edit.choice.toInt(), it)) }
            Pick.Mode -> OptionList(
                listOf(ChatMode.ASK, ChatMode.AUTO).map {
                    val allowed = it == ChatMode.ASK || card.allowAuto
                    Option(it, it.title, if (allowed) it.hint else "The parent chat is in Ask", it.symbol, enabled = allowed)
                },
                edit.mode,
            ) {
                change(edit.copy(mode = it))
                close()
            }
        }
    }
}

/** Decided: one quiet line, and below it on what it was to run. */
@Composable
private fun Started(card: WorkerCard, start: SubchatStart, device: (String) -> PairedDevice?, open: () -> Unit, dismiss: () -> Unit) {
    val symbol = when (card.state) {
        WorkerState.DRAFT, WorkerState.WAITING -> R.drawable.sym_schedule
        WorkerState.STARTING -> R.drawable.sym_arrow_upward
        WorkerState.STARTED -> R.drawable.sym_check
        WorkerState.FAILED -> R.drawable.sym_error
    }
    Row(Modifier.heightIn(min = T.Control.touch), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            QuietLine(symbol, start.title, wraps = true, tint = if (card.state == WorkerState.FAILED) T.Color.State.failed() else T.Color.Text.secondary())
            val choice = start.choice
            if (card.state != WorkerState.STARTED && choice != null) Text(
                modelTitle(startSettings(card, choice, device(choice.device))), Modifier.padding(start = INDENT),
                color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            )
        }
        start.action?.let { LineButton(it.title) { if (it == SubchatStart.Action.Open) open() else dismiss() } }
    }
}

/** A card of a subchat. It is answered on the subchat's own device, so the answer counts in both chats. */
@Composable
internal fun FromSubchat(session: Session, card: SubchatCard, overChat: Boolean = false) {
    val device = card.subchat.device ?: return
    val chat = card.subchat.row.chat
    val source = CardSource(AitvarasGlyph.of(chat.glyph).drawable, chat.title, overChat) { session.open(device, chat.id) }
    CompositionLocalProvider(LocalCardSource provides source) {
        when (card) {
            is SubchatCard.Row -> TranscriptRowView(card.row, { session.cardInputs(chat.id, it) }, remember(device, chat.id) { Actions(session, chat.id, device) })
            is SubchatCard.Approval -> WaitingCardView(session, device, card.card, session.cardInputs(chat.id, card.card.id))
            is SubchatCard.Proposal -> Proposal(session, device.core, card.proposal)
        }
    }
}

/** A row on a card that opens something. */
@Composable
internal fun WellRow(label: String, hint: String, open: () -> Unit) = well { ListRow(label, hint, onClick = open) { Next() } }

@Composable
private fun well(content: @Composable () -> Unit) = Box(Modifier.clip(RoundedCornerShape(T.Radius.smTouch)).background(T.Color.Surface.cardWell())) { content() }

/** A change to settings, servers or permissions an agent asks for (D16). Nothing changes before Approve. */
@Composable
internal fun Proposal(session: Session, core: RemoteCore, proposal: ProposalView) {
    // Secrets: only here, until they are sent or the card changes.
    val credentials = remember(proposal.status) { mutableStateMapOf<ProposalFieldView, String>() }
    val inputs = remember(proposal.status) { CardInputs() }
    val pending = proposal.status == "pending"
    fun decide(approve: Boolean) = session.act {
        val fields = if (approve) credentials.map { ProposalCredential(it.key.server, it.key.field, it.value) } else emptyList()
        core.decideProposal(proposal.id, proposal.revision, approve, fields)
        credentials.clear()
    }
    proposal.connects?.let { return ConnectCard(session, core, proposal, it, inputs, ::decide) }
    AskCard(
        R.drawable.sym_tune,
        // Declined, it is a line in the turn's details; accepted, it stays only while a server needs the user.
        if (pending) proposal.question else if (proposal.waits) "Finish setting up" else "All set up",
        if (pending && proposal.revision > 1u) "The previous values changed. Review this update." else null,
        if (proposal.waits) CardTone.NeedsYou else CardTone.Quiet,
        if (pending) listOf(
            CardButton("Reject", ButtonKind.Secondary, needsReady = false) { decide(false) },
            CardButton("Approve", ButtonKind.Primary) { decide(true) },
        ) else emptyList(),
        inputs,
        ready = !pending || proposal.fields.none { credentials[it].isNullOrEmpty() },
        body = {
            Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
                if (pending) for (change in proposal.changes) change.skill?.let { SkillText(it, change.warning, named = proposal.changes.size > 1) } ?: Changed(change)
                for (server in proposal.servers) key(server.id, server.status) { ServerReview(session, core, proposal.id, server) }
                if (pending) for (field in proposal.fields) SecretField("${field.server}: ${field.field}", credentials[field].orEmpty()) { credentials[field] = it }
            }
        },
    )
}

/** The hosted server a proposal is about, when it is about nothing else and wasn't turned down: it gets the connect card. */
internal val ProposalView.connects: ProposalConnectView? get() = changes.singleOrNull()?.connect.takeIf { status != "rejected" }

/** What the card asks. A skill alone is asked for by its name. */
internal val ProposalView.question: String
    get() {
        val skill = changes.singleOrNull()?.skill ?: return "Change your configuration?"
        return if (skill.replaces) "Change the skill “${skill.name}”?" else "Add the skill “${skill.name}”?"
    }

/** What the card is called at each step (mcp-servers.md, "The connect card"). */
internal fun ProposalView.connectTitle(name: String): String {
    val server = servers.firstOrNull()
    return when {
        status == "pending" -> "Connect $name?"
        server == null -> "Connecting $name…"
        server.status == "enabled" -> "$name is connected"
        server.keys.isNotEmpty() -> "$name needs a key"
        server.needsSignIn && server.problem == null -> "Sign in to $name"
        server.needsSignIn || server.status == "failed" -> "$name isn't connected"
        else -> "Connecting $name…"
    }
}

/** "Connect <service>": one card from the question to the connected server. */
@Composable
private fun ConnectCard(session: Session, core: RemoteCore, proposal: ProposalView, connect: ProposalConnectView, inputs: CardInputs, decide: (Boolean) -> Unit) {
    val pending = proposal.status == "pending"
    val server = proposal.servers.firstOrNull()
    AskCard(
        R.drawable.sym_language, proposal.connectTitle(connect.name), "${connect.scope}, on ${connect.location}",
        if (proposal.waits) CardTone.NeedsYou else CardTone.Quiet,
        if (pending) listOf(
            CardButton("Not Now", ButtonKind.Secondary, needsReady = false) { decide(false) },
            CardButton("Connect", ButtonKind.Primary) { decide(true) },
        ) else emptyList(),
        inputs,
        body = when {
            pending -> ({ Reached(connect, proposal.changes.first().warning) })
            server != null -> ({ key(server.id, server.status) { ServerReview(session, core, proposal.id, server, alone = true) } })
            else -> null
        },
    )
}

/** The whole address, wrapped rather than cut: it says who gets the data. */
@Composable
private fun Reached(connect: ProposalConnectView, warning: String?) = Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch)).background(T.Color.Surface.cardWell()).padding(T.Space.md),
        verticalArrangement = Arrangement.spacedBy(T.Space.xs),
    ) {
        SelectionContainer { Text(connect.address, color = T.Color.Text.primary(), style = monoText()) }
        if (connect.headers.isNotEmpty()) Text("Sent with every request:", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        for (header in connect.headers) SelectionContainer { Text(header, color = T.Color.Text.primary(), style = monoText()) }
    }
    warning?.let { Box(Modifier.clip(RoundedCornerShape(T.Radius.smTouch))) { RiskLine(R.drawable.sym_gpp_maybe, it, "Careful: $it") } }
}

/** A change of a value reads as one thing: what it is, then old and new. */
@Composable
private fun Changed(change: ProposalChangeView) = Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch)).background(T.Color.Surface.cardWell()).padding(horizontal = 14.dp, vertical = 10.dp)) {
        Text(change.label, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        SelectionContainer {
            FlowRow(
                Modifier.padding(top = 2.dp).semantics(mergeDescendants = true) { contentDescription = "Before ${change.before}, after ${change.after}" },
                horizontalArrangement = Arrangement.spacedBy(T.Space.sm), itemVerticalAlignment = Alignment.CenterVertically,
            ) {
                Text(change.before, color = T.Color.Text.secondary(), style = TypeRole.Title3.style().copy(textDecoration = TextDecoration.LineThrough))
                Symbol(R.drawable.sym_arrow_forward, tint = T.Color.Text.secondary(), size = 15.dp)
                Text(change.after, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold))
            }
        }
    }
    change.warning?.let { Box(Modifier.clip(RoundedCornerShape(T.Radius.smTouch))) { RiskLine(R.drawable.sym_gpp_maybe, it, "Careful: $it") } }
}

/** How many tools a card shows at once; more are folded behind their counts. */
private const val MOST_TOOLS = 8

@Composable
private fun ServerReview(
    session: Session, core: RemoteCore, proposal: String, server: ProposalServerView,
    /** On the connect card, whose head already names it. */
    alone: Boolean = false,
) {
    // They outlive the card, for these tools as they are now: others never take them over.
    val marks = session.cardInputs(proposal, "${server.id} ${server.tools}").marks
    var choosing by remember { mutableStateOf<String?>(null) }
    var all by remember { mutableStateOf(false) }
    var working by remember { mutableStateOf(false) }
    val keys = remember(server.keys, server.otherKeys) { mutableStateMapOf<String, String>() }
    // The user enters a key instead of trying again.
    var entering by remember(server.status, server.otherKeys) { mutableStateOf(false) }
    val headers = server.keys.ifEmpty { if (entering) server.otherKeys else emptyList() }
    val gate = LocalCardGate.current
    val ready = !working && gate.armed
    fun run(work: suspend () -> Unit) {
        working = true
        session.act {
            try {
                work()
            } finally {
                working = false
            }
        }
    }
    fun submit(picks: List<ProposalToolChoice>?) = if (gate.takes()) run { core.reviewProposalServer(proposal, server.id, picks) } else Unit
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
        if (!alone) Text(server.name, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
        when {
            server.status == "enabled" -> {
                if (!alone) QuietLine(R.drawable.sym_check_circle, "Server is on")
                if (server.hosted) Text(ToolMarks.counts(server.tools.map { it.mark }), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                if (server.hosted && server.tools.isNotEmpty()) Text(ToolMarks.names(server.tools.map { it.tool }), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
            // Hosted servers turn on by themselves once these are done.
            headers.isNotEmpty() -> {
                val note = if (entering) "The key stays on the device the chat runs on." else "It needs a key: it has no browser sign-in. The key stays on the device the chat runs on."
                Text(note, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                // Until the next Connect.
                if (!working) server.problem?.let { Problem(it) }
                for (header in headers) SecretField(if (headers.size == 1) "Key" else header, keys[header].orEmpty()) { keys[header] = it }
                AitvarasButton("Connect", kind = ButtonKind.Primary, enabled = ready && headers.all { keys[it].orEmpty().isNotBlank() }) {
                    if (!gate.takes()) return@AitvarasButton
                    val entered = headers.map { ProposalCredential(server.name, it, keys[it].orEmpty()) }
                    keys.clear()
                    entering = false
                    run { core.enterServerKey(proposal, server.id, entered) }
                }
            }
            // With a reason it couldn't start there, and trying again helps.
            server.needsSignIn && server.problem == null -> Text(
                "Sign in with Aitvaras on the device the chat runs on: Settings, MCP servers.",
                color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            )
            server.status == "ready" -> {
                Text(ToolMarks.counts(server.tools.map { marks[it.tool] ?: it.mark }), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                val row: @Composable (ToolMarkView) -> Unit = { tool -> WellRow(tool.tool, ToolMarks.title(marks[tool.tool] ?: tool.mark)) { choosing = tool.tool } }
                if (server.tools.size <= MOST_TOOLS) {
                    for (tool in server.tools) row(tool)
                } else {
                    if (all) LazyColumn(Modifier.heightIn(max = T.Layout.rowHeightTouch * MOST_TOOLS), verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
                        items(server.tools, key = { it.tool }) { row(it) }
                    }
                    LineButton(if (all) "Show less" else "Show all ${server.tools.size} tools") { all = !all }
                }
                AitvarasButton("Turn On Server", kind = ButtonKind.Primary, enabled = ready) {
                    submit(marks.map { ProposalToolChoice(it.key, ToolMarks.risk(it.value)) })
                }
            }
            server.status == "failed" -> {
                // An older version on the other device gives no reason.
                if (!working) Problem(server.problem ?: "Connection check failed.")
                if (server.otherKeys.isNotEmpty()) AitvarasButton(if (server.hasKey) "Use Another Key" else "Enter a Key", enabled = ready) { entering = true }
                AitvarasButton("Try Again", enabled = ready) { submit(null) }
            }
            else -> {
                Text("Waiting for a connection check.", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                AitvarasButton("Check Connection", enabled = ready) { submit(null) }
            }
        }
        // Until it is connected, also while something runs (mcp-servers.md, "Declining later").
        if (server.status != "enabled") AitvarasButton(if (alone) "Not Now" else "Reject", enabled = gate.armed) { if (gate.takes()) session.act { core.declineProposalServer(proposal, server.id) } }
    }
    val tool = server.tools.firstOrNull { it.tool == choosing } ?: return
    Sheet(tool.tool, { choosing = null }) {
        OptionList(ToolMarks.allowed(tool.mark).map { Option(it, ToolMarks.title(it)) }, marks[tool.tool] ?: tool.mark) {
            marks[tool.tool] = it
            choosing = null
        }
    }
}

/** Why the last check failed, in the core's words. */
@Composable
private fun Problem(text: String) = QuietLine(R.drawable.sym_error, text, wraps = true, tint = T.Color.State.failed())

/** A key or password. Only dots show, and it isn't kept here. */
@Composable
fun SecretField(name: String, value: String, change: (String) -> Unit) = BasicTextField(
    value, typing(change), Modifier.keepsSwipes().fillMaxWidth().semantics { contentDescription = name }, singleLine = true, textStyle = TypeRole.Row.style().copy(color = T.Color.Text.primary()),
    cursorBrush = SolidColor(T.Color.Line.focus()), visualTransformation = PasswordVisualTransformation(),
    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
    decorationBox = { field ->
        Row(
            Modifier.background(T.Color.Surface.cardWell(), RoundedCornerShape(T.Radius.smTouch)).heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            Symbol(R.drawable.sym_lock, tint = T.Color.Text.secondary(), size = 18.dp)
            Box(Modifier.weight(1f)) {
                if (value.isEmpty()) Text(name, color = T.Color.Text.secondary(), style = TypeRole.Row.style())
                field()
            }
        }
    },
)

object ToolMarks {
    fun title(mark: ToolMarkKind) = when (mark) {
        ToolMarkKind.READ -> "Read"
        ToolMarkKind.CHANGE -> "Change"
        ToolMarkKind.CRITICAL -> "Critical"
    }

    /** How many tools a server has and what they may do, however many there are. */
    fun counts(marks: List<ToolMarkKind>): String {
        if (marks.isEmpty()) return "It has no tools."
        val counts = listOf(ToolMarkKind.READ, ToolMarkKind.CHANGE, ToolMarkKind.CRITICAL).mapNotNull { kind -> marks.count { it == kind }.takeIf { it > 0 }?.let { "$it ${title(kind)}" } }
        return "${marks.size} ${if (marks.size == 1) "tool" else "tools"}: ${counts.joinToString()}"
    }

    /** Tool names come from the server: a few, each on a short leash. */
    fun names(tools: List<String>): String {
        val shown = tools.take(8).joinToString { if (it.length > 40) it.take(40) + "…" else it }
        return if (tools.size > 8) "$shown and ${tools.size - 8} more" else shown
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
internal fun Handover(handover: HandoverView, answer: (HandoverChoice) -> Unit) {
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
