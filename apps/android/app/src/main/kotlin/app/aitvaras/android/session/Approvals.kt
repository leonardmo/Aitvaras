package app.aitvaras.android.session

import uniffi.aitvaras_ffi.RemoteCoreInterface
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow

/** How far a yes on a card goes. */
enum class ApprovalReach { Once, Pair, Project }

object Approvals {
    /** On a card that lets two chats talk, the plain yes covers these two, not one message. */
    fun reach(card: ApprovalCardView, forProject: Boolean) = when {
        forProject -> ApprovalReach.Project
        card.conversation -> ApprovalReach.Pair
        else -> ApprovalReach.Once
    }

    /**
     * The cards of [chat] that its transcript doesn't show, such as those of
     * Aitvaras's own tools. A card is never there twice.
     */
    fun outsideTranscript(cards: List<ApprovalCardView>, chat: String, rows: List<TranscriptRow>): List<ApprovalCardView> {
        val shown = rows.mapNotNull { row -> (row.item as? TranscriptItem.Approval)?.takeIf { it.actionable }?.cardId }.toSet()
        return cards.filter { it.chat == chat && it.id !in shown }
    }
}

/** Sends exactly what the card says ([Approvals.reach]). */
suspend fun RemoteCoreInterface.approve(card: ApprovalCardView, forProject: Boolean) = when (Approvals.reach(card, forProject)) {
    ApprovalReach.Once -> approve(card.id, false)
    ApprovalReach.Pair -> approvePair(card.id)
    ApprovalReach.Project -> approve(card.id, true)
}
