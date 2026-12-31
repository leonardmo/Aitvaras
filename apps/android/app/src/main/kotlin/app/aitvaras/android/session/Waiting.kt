package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import uniffi.aitvaras_ffi.CardDeskInterface
import uniffi.aitvaras_viewmodels.SubchatRow
import uniffi.aitvaras_viewmodels.WaitingCard as CoreCard
import uniffi.aitvaras_viewmodels.WaitingPlace
import uniffi.aitvaras_viewmodels.WaitingShown
import uniffi.aitvaras_viewmodels.WaitingView

/**
 * Cards of other chats over the open one (transcript-and-cards.md, "From any chat"). The core decides which one is on top and
 * which answers count. Used on the main thread only.
 */
class Waiting(main: CoroutineScope, cards: () -> CardDeskInterface) {
    private val desk by lazy(cards)

    /** Every chat with a card, on each device. */
    val chats = Subchats(null, main)
    var view by mutableStateOf(NOTHING)
        private set

    /** What the cards come from, the open chat, and how many devices wait for a yes that the user can give here. */
    data class Source(val places: List<WaitingPlace>, val open: String?, val devices: Int = 0)

    fun update(source: Source) {
        // Nothing waits and nothing did.
        if (view == NOTHING && source.devices == 0 && source.places.all { it.chats.isEmpty() && it.approvals.isEmpty() }) return
        view = desk.update(source.places, source.open, source.devices.toUInt())
    }

    fun look() {
        view = desk.view()
    }

    fun open() {
        view = desk.open()
    }

    fun close() {
        if (view.shown != null) view = desk.putAway()
    }

    fun next() {
        view = desk.next()
    }

    /** Whether an answer to the card that appeared as [turn] counts. */
    fun takes(turn: ULong): Boolean = desk.answer(turn).also { look() }

    companion object {
        private val NOTHING = WaitingView(null, 0u, null)
    }
}

/** A copy has no cards of its own, so those of its chat count. */
val Session.waitingSource
    get() = Waiting.Source(
        devices.map { WaitingPlace(it.id, it.row.name, it.isCurrent, waiting.chats.rows(it), it.waitingCards.map { card -> card.id }) },
        chat?.takeIf { it.device != null }?.id,
        devicesToLetIn.size + accessAsks.size,
    )

/** The card on top, as the parent of a subchat shows it. Null once its device is gone. */
fun Session.card(shown: WaitingShown): SubchatCard? {
    val device = devices.firstOrNull { it.id == shown.device } ?: return null
    val from = PlacedSubchat(device, SubchatRow(shown.chat, "", 0u, null, emptyList(), emptyList(), emptyList()))
    return when (val card = shown.card) {
        is CoreCard.Row -> SubchatCard.Row(from, card.row)
        is CoreCard.Approval -> SubchatCard.Approval(from, card.card)
        is CoreCard.Proposal -> SubchatCard.Proposal(from, card.proposal)
    }
}
