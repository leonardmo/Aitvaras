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
}
