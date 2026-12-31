package app.aitvaras.android.session

import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.chats.Reach
import app.aitvaras.android.ui.dot
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.ScreenSubscription
import uniffi.aitvaras_viewmodels.SubchatsListener
import app.aitvaras.android.ui.chat.title
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ModelServerRow
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.SignInState
import uniffi.aitvaras_viewmodels.SubchatRow
import uniffi.aitvaras_viewmodels.SubchatsPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.WorkerCard
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.WorkerState

/** A subchat of the open chat and the device that runs it. */
data class PlacedSubchat(
    val device: PairedDevice?, val row: SubchatRow,
    /** Why its device can't be reached: the row is the last one it sent. */
    val away: String? = null,
) {
    val id get() = row.chat.id
    val isActive get() = row.chat.state == ChatState.RUNNING || row.chat.state == ChatState.NEEDS_YOU
    val step get() = listOfNotNull(row.step.ifEmpty { null }, away).joinToString(", ")

    /** Since when it runs or waits. Nobody knows that of one that is away. */
    val since get() = row.sinceMs?.toLong()?.takeIf { away == null }

    /** Only something new can be taken off the list. */
    val canDismiss get() = !isActive && row.chat.unseen && away == null
}

/**
 * The open chat's subchats on every paired device (chat.md, "Subchats"), or without a [parent] every chat that waits for the
 * user. Used on the main thread only.
 */
class Subchats(private val parent: String?, private val main: CoroutineScope) {
    private class Followed(val list: KeyedList<SubchatRow>, val subscription: ScreenSubscription)

    private val followed = mutableStateMapOf<PairedDevice, Followed>()
    private var closed = false

    /** The most urgent first. */
    val rows: List<PlacedSubchat>
        get() = merged(followed.flatMap { (device, of) -> of.list.rows.map { PlacedSubchat(device, it, away(device)) } })

    fun rows(device: PairedDevice): List<SubchatRow> = followed[device]?.list?.rows.orEmpty()

    /** Follows these devices and no others. */
    fun follow(devices: List<PairedDevice>) {
        if (closed) return
        for (gone in followed.keys - devices.toSet()) followed.remove(gone)?.let { main.launch { it.subscription.end() } }
        for (device in devices) if (device !in followed) {
            val list = KeyedList<SubchatRow>()
            val listener = object : SubchatsListener {
                override fun onPatches(patches: List<SubchatsPatch>) {
                    main.launch { list.apply(patches.map { it.edit() }) }
                }
            }
            followed[device] = Followed(list, if (parent == null) device.core.subscribeWaiting(listener) else device.core.subscribeSubchats(parent, listener))
        }
    }

    suspend fun close() {
        closed = true
        val open = followed.values.toList()
        followed.clear()
        for (one in open) one.subscription.end()
    }

    companion object {
        private fun away(device: PairedDevice) = device.awayWords.takeUnless { device.isCurrent }

        /**
         * The most urgent first, also between devices; then in the order they were started, which their ids are in. While a
         * subchat moves two devices may send it: the one in reach counts.
         */
        fun merged(rows: List<PlacedSubchat>): List<PlacedSubchat> =
            rows.sortedBy { it.away != null }.distinctBy { it.id }.sortedWith(compareBy({ it.row.urgency }, { it.id }))
    }
}

/** What the strip above the composer says (composer.md, "Subchats above the composer"). */
class SubchatStrip(private val subchats: List<PlacedSubchat>, private val showsAll: Boolean = false) {
    /** "3 subchats, 2 running, 1 needs you". */
    val title: String
        get() {
            val needs = subchats.count { it.row.chat.dot == DotState.NeedsYou }
            fun count(state: ChatState) = subchats.count { it.row.chat.state == state && it.row.chat.dot != DotState.NeedsYou }
            val parts = listOf(
                count(ChatState.RUNNING) to "running", count(ChatState.FINISHED) to "finished", count(ChatState.FAILED) to "failed", needs to if (needs == 1) "needs you" else "need you",
            )
            return (listOf(if (subchats.size == 1) "1 subchat" else "${subchats.size} subchats") + parts.filter { it.first > 0 }.map { "${it.first} ${it.second}" }).joinToString(", ")
        }
    val shown get() = if (showsAll) subchats else subchats.take(SHOWN)
    val more get() = (subchats.size - shown.size).takeIf { it > 0 }?.let { "$it more" }
    val canStop get() = subchats.any { it.isActive }

    private companion object {
        const val SHOWN = 3
    }
}

/** One card of a subchat, as the parent shows it. */
sealed interface SubchatCard {
    val subchat: PlacedSubchat
    val id: String

    /** An approval, a plan or questions of its own transcript. */
    data class Row(override val subchat: PlacedSubchat, val row: TranscriptRow) : SubchatCard {
        override val id get() = "${subchat.id} row ${row.seq}"
    }

    /** An approval of one of Aitvaras's own tools. */
    data class Approval(override val subchat: PlacedSubchat, val card: ApprovalCardView) : SubchatCard {
        override val id get() = "${subchat.id} card ${card.id}"
    }

    data class Proposal(override val subchat: PlacedSubchat, val proposal: ProposalView) : SubchatCard {
        override val id get() = "${subchat.id} proposal ${proposal.id} ${proposal.revision}"
    }

    companion object {
        /** Everything of [subchats] that waits for the user. A device that doesn't let this phone in can't be answered. */
        fun waiting(subchats: List<PlacedSubchat>): List<SubchatCard> = subchats.filter { it.device?.isBlocked != true }.flatMap { subchat ->
            subchat.row.cards.filter { it.item.waits }.map { Row(subchat, it) } + subchat.row.approvals.map { Approval(subchat, it) } +
                subchat.row.proposals.filter { it.waits }.map { Proposal(subchat, it) }
        }
    }
}

/** What a start card or its resolved line says, the same in every app (design/turns.json, "starts"). */
class SubchatStart(
    private val card: WorkerCard,
    /** The subchat's title, once its chat is in the list. */
    private val subchat: String?,
) {
    enum class Action(val title: String) { Cancel("Cancel"), Open("Open"), Dismiss("Dismiss") }

    val waits get() = card.state == WorkerState.DRAFT
    val choice get() = card.choices.getOrNull(card.edit.choice.toInt())
    private val device get() = choice?.let { deviceLabel(it, card.choices) } ?: "its device"

    val title
        get() = when (card.state) {
            WorkerState.DRAFT -> "Start a subchat?"
            WorkerState.WAITING -> "Waiting for $device"
            WorkerState.STARTING -> "Starting on $device"
            WorkerState.STARTED -> if (subchat == null) "Started a subchat" else "Started: $subchat"
            WorkerState.FAILED -> "Couldn't start. Its device, account or model may no longer be available"
        }
    val action
        get() = when (card.state) {
            WorkerState.DRAFT, WorkerState.STARTING -> null
            WorkerState.WAITING -> Action.Cancel
            WorkerState.STARTED -> Action.Open
            WorkerState.FAILED -> Action.Dismiss
        }

    companion object {
        /** The core takes no longer brief. */
        const val BRIEF_BYTES = 8192

        /** Devices with the same name get the start of their id. */
        fun deviceLabel(choice: WorkerChoice, among: List<WorkerChoice>): String {
            val others = among.filter { it.name == choice.name && it.device != choice.device }
            if (others.isEmpty()) return choice.name
            var length = 6
            while (length < choice.device.length && others.any { it.device.take(length) == choice.device.take(length) }) length++
            return "${choice.name} (${choice.device.take(length)})"
        }
    }
}

/** The core offers whole choices (device, agent, account, model and effort); the card asks for them one at a time. All of these are indices into them. */
class StartPicks(private val choices: List<WorkerChoice>) {
    /** The first choice of each device. */
    val devices get() = choices.indices.distinctBy { choices[it].device }

    /**
     * What the sheet chose, with its effort where that is offered; an agent or account alone starts on [model] null. The
     * parent's account comes first, so it is the one without an [account].
     */
    fun index(device: String, agent: ChatAgent, account: String?, model: String?, effort: String): Int? {
        val there = choices.indices.filter {
            val own = choices[it]
            own.device == device && own.agent == agent && (model == null || own.model == model) && (account == null || own.account == null || own.account == account)
        }
        return there.firstOrNull { choices[it].effort == effort } ?: there.firstOrNull()
    }

    /** The same on another device as far as it has it: the account of that name, then the model with its effort, else the model, else the agent. */
    fun move(from: Int, device: String): Int {
        val old = choices.getOrNull(from) ?: return 0
        val all = choices.indices.filter { choices[it].device == device }
        val there = all.filter { old.accountName != null && choices[it].agent == old.agent && choices[it].accountName.equals(old.accountName, ignoreCase = true) }.ifEmpty { all }
        return there.firstOrNull { choices[it].agent == old.agent && choices[it].model == old.model && choices[it].effort == old.effort }
            ?: there.firstOrNull { choices[it].agent == old.agent && choices[it].model == old.model }
            ?: there.firstOrNull { choices[it].agent == old.agent } ?: there.firstOrNull() ?: from
    }
}

/**
 * The composer's sheet for a subchat that waits for Start: what its device says about its agents, cut down to what the
 * core offers for this one (transcript-and-cards.md, "Subchats").
 */
class StartOffer(val agents: List<ChatAgent>, val accounts: List<AgentAccount>, val servers: List<ModelServerRow>?) {
    companion object {
        /** [choices] are one device's. A model it didn't tell this phone about goes by its id. */
        fun of(choices: List<WorkerChoice>, accounts: List<AgentAccount>, servers: List<ModelServerRow>?, listed: (ChatAgent) -> List<ChatModel> = { emptyList() }): StartOffer {
            val agents = choices.map { it.agent }.distinct().sortedBy { it.ordinal }
            return StartOffer(
                agents,
                (agents - ChatAgent.PI).flatMap { agent ->
                    choices.filter { it.agent == agent }.groupBy { accountOf(it, accounts) }.map { (id, own) ->
                        val account = accounts.firstOrNull { it.id == id }
                        val models = models(account?.models ?: listed(agent), own)
                        // One this phone doesn't know goes by the name on the choice.
                        account?.copy(models = models)
                            ?: AgentAccount(id, agent, listOfNotNull(agent.title, own.first().accountName?.let { "($it)" }).joinToString(" "), own.first().accountName.orEmpty(), SignInState.UNKNOWN, null, null, models, null)
                    }
                },
                servers?.map { server -> server.copy(models = server.models.filter { model -> choices.any { it.agent == ChatAgent.PI && it.model == model.choice } }) }?.filter { it.models.isNotEmpty() },
            )
        }

        /** The account [choice] runs on: an older device takes the agent's first one. */
        fun accountOf(choice: WorkerChoice, accounts: List<AgentAccount>) = choice.account ?: accounts.firstOrNull { it.agent == choice.agent }?.id ?: choice.agent.id

        private fun models(known: List<ChatModel>, choices: List<WorkerChoice>): List<ChatModel> {
            fun efforts(model: String) = choices.filter { it.model == model && it.effort.isNotEmpty() }.map { it.effort }.distinct()
            val offered = known.filter { model -> choices.any { it.model == model.id } }.map { model -> model.copy(efforts = model.efforts.filter { it in efforts(model.id) }) }
            val rest = choices.map { it.model }.distinct().filter { id -> id.isNotEmpty() && offered.none { it.id == id } }
            return offered + rest.map { ChatModel(it, it, "", efforts(it), null, isDefault = false, more = false) }
        }
    }
}

/** Why a mode can't be chosen in a subchat: it never may more than its parent (chat.md, "Subchats"). */
class ModeLimit(val most: ChatMode, val reason: String) {
    fun allows(mode: ChatMode) = mode.ordinal <= most.ordinal

    companion object {
        private fun above(parent: ChatMode) = "The parent chat is in " + when (parent) {
            ChatMode.ASK -> "Ask"
            ChatMode.AUTO -> "Auto"
            ChatMode.FULL_ACCESS -> "Full access"
        }

        fun of(chat: ChatSummary) = chat.modeLimit?.let { ModeLimit(it, above(it)) }

        /** A new one starts in Ask or Auto. */
        fun forNew(parent: ChatSummary) =
            if (parent.mode == ChatMode.FULL_ACCESS) ModeLimit(ChatMode.AUTO, "Once the subchat runs") else ModeLimit(parent.mode, above(parent.mode))
    }
}

/** The chats for which the user changed how their subchats show, kept on this phone. */
class ChatSet(private val kept: SharedPreferences, private val key: String) {
    var ids by mutableStateOf(kept.getString(key, null)?.split(' ').orEmpty().filter { it.isNotEmpty() })
        private set

    operator fun contains(chat: String) = chat in ids

    fun toggle(chat: String) {
        // The oldest go, so deleted chats don't pile up.
        ids = (if (chat in ids) ids - chat else ids + chat).takeLast(KEPT)
        kept.edit { putString(key, ids.joinToString(" ")) }
    }

    companion object {
        const val KEPT = 200

        /** Parents whose subchats are folded in the list. They start open. */
        const val FOLDED = "folded"

        /** Parents whose strip above the composer is open. It starts folded. */
        const val OPEN_STRIP = "openStrip"
    }
}
