package app.aitvaras.android

import app.aitvaras.android.session.ActivityLog
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.aitvaras_viewmodels.ActivityOutcome
import uniffi.aitvaras_viewmodels.ActivityPatch
import uniffi.aitvaras_viewmodels.ActivityRow
import uniffi.aitvaras_viewmodels.WindowRequest

class ActivityLogTest {
    private val asked = mutableListOf<WindowRequest>()
    private val log = ActivityLog(asked::add)

    private fun row(seq: Int) = ActivityRow(seq.toULong(), "id-$seq", "Bash", "Entry $seq", null, emptyList(), ActivityOutcome.SUCCEEDED, "Ran", null, null, 0uL)

    private val shown get() = log.rows.map { it.seq.toInt() }

    @Test
    fun aWindowMovesBothWays() {
        log.apply(listOf(ActivityPatch.Reset(listOf(row(5), row(6)), 6uL, 0uL)))
        log.apply(listOf(ActivityPatch.Prepend(listOf(row(3), row(4))), ActivityPatch.TrimBack(1u), ActivityPatch.Counts(7uL, 2uL)))
        assertEquals(listOf(3, 4, 5), shown)
        assertEquals(2L, log.newer)
        log.apply(listOf(ActivityPatch.TrimFront(2u), ActivityPatch.Append(listOf(row(6), row(7)))))
        assertEquals(listOf(5, 6, 7), shown)
        assertFalse(log.outOfSync)
    }

    @Test
    fun aTrimThatDoesNotFitIsNoticedAndRepairedByTheNextReset() {
        log.apply(listOf(ActivityPatch.Reset(listOf(row(1)), 1uL, 0uL), ActivityPatch.TrimFront(4u)))
        assertEquals(emptyList<Int>(), shown)
        assertTrue(log.outOfSync)
        log.apply(listOf(ActivityPatch.Reset(listOf(row(1)), 1uL, 0uL)))
        assertFalse(log.outOfSync)
    }

    @Test
    fun theSameWindowIsAskedForOnce() {
        log.toEnd()
        log.around(9uL)
        log.around(9uL)
        log.toEnd()
        assertEquals(2, asked.size)
        assertEquals(ActivityLog.tail, asked.last())
    }
}
