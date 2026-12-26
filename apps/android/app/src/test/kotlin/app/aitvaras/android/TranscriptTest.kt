package app.aitvaras.android

import app.aitvaras.android.session.Transcript
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.MarkerTone
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.StreamChange
import uniffi.aitvaras_viewmodels.Streaming
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.WindowRequest

class TranscriptTest {
    private val asked = mutableListOf<WindowRequest>()
    private val transcript = Transcript { asked += it }

    private fun row(seq: Int, text: String = "row $seq") = TranscriptRow(seq.toULong(), TranscriptItem.Marker(text, MarkerTone.INFO))
    private fun rows(range: IntRange) = range.map { row(it) }
    private val live = TranscriptLive(state = ChatState.RUNNING, queue = emptyList(), stop = null, nextWakeupMs = null)
    private fun reset(range: IntRange, total: Int = range.last, newer: Int = 0) =
        TranscriptPatch.Reset(rows(range), total.toULong(), newer.toULong(), live, null)
    private fun block(name: String) = MdBlock(0u, 0u, null, MdBlockKind.Math(name))
    private val shown get() = transcript.rows.map { it.seq.toInt() }

    @Test
    fun theWindowMovesWithItsPatches() {
        assertFalse(transcript.hasLoaded)
        transcript.apply(listOf(reset(5..8)))
        transcript.apply(listOf(TranscriptPatch.Append(rows(9..10)), TranscriptPatch.TrimFront(2u), TranscriptPatch.Prepend(rows(6..6)), TranscriptPatch.TrimBack(1u)))
        assertEquals(listOf(6, 7, 8, 9), shown)
        assertTrue(transcript.hasLoaded)
        assertTrue(transcript.hasOlder)
        assertFalse(transcript.outOfSync)
    }

    @Test
    fun anUpdateReplacesTheRowWithTheSameNumber() {
        transcript.apply(listOf(reset(1..3), TranscriptPatch.Update(listOf(row(2, "changed")))))
        assertEquals("changed", (transcript.rows[1].item as TranscriptItem.Marker).text)
        assertEquals(listOf(1, 2, 3), shown)
        assertFalse(transcript.hasOlder)
    }

    @Test
    fun patchesThatDoNotFitLoseNothingAndTheNextResetRepairs() {
        transcript.apply(listOf(reset(1..2), TranscriptPatch.Update(listOf(row(7)))))
        assertEquals(listOf(1, 2), shown)
        assertTrue(transcript.outOfSync)
        transcript.apply(listOf(TranscriptPatch.TrimFront(9u)))
        assertEquals(emptyList<Int>(), shown)
        transcript.apply(listOf(reset(1..4)))
        assertEquals(listOf(1, 2, 3, 4), shown)
        assertFalse(transcript.outOfSync)
    }

    @Test
    fun streamingTextGrowsAndEndsWhenItsRowArrives() {
        transcript.apply(listOf(reset(1..1), TranscriptPatch.Stream(StreamChange.Start(Streaming(emptyList(), listOf(block("a")))))))
        transcript.apply(listOf(TranscriptPatch.Stream(StreamChange.Grow(listOf(block("a")), listOf(block("b"))))))
        assertEquals(listOf(block("a")), transcript.streaming?.committed)
        assertEquals(listOf(block("b")), transcript.streaming?.tail)
        transcript.apply(listOf(TranscriptPatch.Append(rows(2..2)), TranscriptPatch.Stream(StreamChange.End)))
        assertNull(transcript.streaming)
        assertEquals(listOf(1, 2), shown)
    }

    @Test
    fun theSameWindowIsAskedForOnce() {
        transcript.toEnd()
        assertEquals(emptyList<WindowRequest>(), asked)
        transcript.around(40uL)
        transcript.around(40uL)
        transcript.toEnd()
        assertEquals(2, asked.size)
        assertEquals(Transcript.tail, asked.last())
    }

    /** A chat of [total] rows where all but [visible] hide in folded turns, answered as the core does. */
    private class Folded(val total: Int, visible: Set<Int>) {
        val asked = mutableListOf<WindowRequest.Around>()
        val transcript: Transcript = Transcript { asked += it as WindowRequest.Around }
        private val all = (1..total).map { TranscriptRow(it.toULong(), TranscriptItem.Marker("row", MarkerTone.INFO), grouped = it !in visible) }

        fun load(range: IntRange) = transcript.apply(
            listOf(
                TranscriptPatch.Reset(
                    all.subList(range.first - 1, range.last), total.toULong(), (total - range.last).toULong(),
                    TranscriptLive(state = ChatState.RUNNING, queue = emptyList(), stop = null, nextWakeupMs = null), null,
                ),
            ),
        )

        /** Asks and loads until nothing more is asked for. */
        fun settle(oldest: Int, newest: Int) {
            repeat(20) {
                val before = asked.size
                transcript.scrolled(oldest.toULong(), newest.toULong())
                if (asked.size == before) return
                val window = asked.last()
                val seq = window.seq.toInt()
                // `WindowRequest::range`: 2,000 rows, a side gets what the other leaves.
                val above = minOf(window.before.toInt(), maxOf(1_000, 2_000 - window.after.toInt()))
                load(maxOf(1, seq - above)..minOf(total, seq + minOf(window.after.toInt(), 2_000 - above)))
            }
            throw AssertionError("it never stops asking")
        }
    }

    @Test
    fun theAnswerOfALongFoldedTurnStays() {
        val chat = Folded(400, visible = setOf(1, 201, 400))
        chat.load(201..400)
        chat.settle(oldest = 201, newest = 400)
        assertEquals(400uL, chat.transcript.rows.last().seq)
        assertTrue(chat.transcript.rows.first().seq <= 51uL)
    }

    @Test
    fun whatFollowsALongFoldedTurnLoads() {
        val chat = Folded(1_000, visible = setOf(1, 2, 900))
        chat.load(1..151)
        chat.settle(oldest = 1, newest = 2)
        assertTrue("the answer behind the turn is loaded", chat.transcript.rows.any { it.seq == 900uL })
        assertEquals(1uL, chat.transcript.rows.first().seq)
    }

    @Test
    fun whatComesBeforeAVeryLongFoldedTurnLoads() {
        val chat = Folded(1_500, visible = setOf(1, 2, 1_400, 1_500))
        chat.load(1_301..1_500)
        chat.settle(oldest = 1_400, newest = 1_500)
        assertTrue("the question above the turn is loaded", chat.transcript.rows.any { it.seq == 2uL })
        assertEquals(1_500uL, chat.transcript.rows.last().seq)
    }

    @Test
    fun scrollingInTheMiddleAsksForNothing() {
        val chat = Folded(1_000, visible = (1..1_000).toSet())
        chat.load(300..600)
        chat.transcript.scrolled(440uL, 450uL)
        assertEquals(emptyList<WindowRequest.Around>(), chat.asked)
    }
}
