package app.aitvaras.android

import app.aitvaras.android.session.ApprovalReach
import app.aitvaras.android.session.Approvals
import app.aitvaras.android.session.approve
import java.lang.reflect.Proxy
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.aitvaras_ffi.RemoteCoreInterface
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow

class ApprovalsTest {
    private fun card(id: String, chat: String? = "chat", conversation: Boolean = false) = ApprovalCardView(
        id = id, title = "Write a file", summary = "notes.txt", detail = "", projectName = null, canAllowForProject = true,
        conversation = conversation, createdMs = 0uL, chat = chat,
    )

    private fun row(cardId: String?, actionable: Boolean = true) = TranscriptRow(
        1uL,
        TranscriptItem.Approval(
            request = "request", cardId = cardId, tool = "Write", summary = "", detail = "", warnings = emptyList(),
            canAllowForProject = true, answered = false, actionable = actionable, reviewing = null, blocked = null, unreviewed = null,
        ),
    )

    private fun outside(cards: List<ApprovalCardView>, vararg rows: TranscriptRow) = Approvals.outsideTranscript(cards, "chat", rows.toList()).map { it.id }

    @Test
    fun aCardInTheTranscriptIsNotShownAgain() = assertEquals(listOf("b"), outside(listOf(card("a"), card("b")), row("a")))

    @Test
    fun aCardWhoseRowCannotBeAnsweredStaysReachable() {
        assertEquals(listOf("a"), outside(listOf(card("a")), row("a", actionable = false)))
        assertEquals(listOf("a"), outside(listOf(card("a")), row(null)))
        assertEquals(listOf("a"), outside(listOf(card("a"))))
    }

    @Test
    fun cardsOfOtherChatsStayOut() = assertEquals(emptyList<String>(), outside(listOf(card("a", chat = "other"), card("b", chat = null))))

    @Test
    fun aPlainYesNeverReachesFurtherThanTheCardSays() {
        assertEquals(ApprovalReach.Once, Approvals.reach(card("a"), forProject = false))
        assertEquals(ApprovalReach.Pair, Approvals.reach(card("a", conversation = true), forProject = false))
        assertEquals(ApprovalReach.Project, Approvals.reach(card("a"), forProject = true))
    }

    /** What reaches the device for a yes on [card]. */
    private fun sent(card: ApprovalCardView, forProject: Boolean): List<Any?> {
        val calls = mutableListOf<List<Any?>>()
        val core = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(RemoteCoreInterface::class.java)) { _, method, args ->
            // The last argument is the coroutine's.
            calls += listOf(method.name) + args.dropLast(1)
            Unit
        } as RemoteCoreInterface
        runBlocking { core.approve(card, forProject) }
        return calls.single()
    }

    @Test
    fun theDeviceGetsExactlyWhatTheCardSays() {
        assertEquals(listOf("approve", "a", false), sent(card("a"), forProject = false))
        assertEquals(listOf("approve", "a", true), sent(card("a"), forProject = true))
        assertEquals(listOf("approvePair", "a"), sent(card("a", conversation = true), forProject = false))
    }
}
