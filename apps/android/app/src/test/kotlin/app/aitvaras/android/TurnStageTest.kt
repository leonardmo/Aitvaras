package app.aitvaras.android

import app.aitvaras.android.session.TurnStage
import app.aitvaras.android.session.TurnWords
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.aitvaras_viewmodels.ActivityEntry
import uniffi.aitvaras_viewmodels.ActivityKind
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase

@RunWith(RobolectricTestRunner::class)
class TurnStageTest {
    private var time = 0L

    private fun call(seq: Int, state: ToolRowState = ToolRowState.RUNNING, kind: ActivityKind = ActivityKind.READ, detail: String = "") =
        ActivityEntry(seq.toULong(), null, kind, "Read", "file $seq", emptyList(), state, detail)

    private fun turn(vararg calls: ActivityEntry, phase: TurnPhase = TurnPhase.WORKING, files: Int = 0, narration: String? = null, all: Int = calls.size) =
        TurnActivity(phase, true, emptyList(), calls.toList(), all.toUInt(), files.toUInt(), narration, null, 0uL, null, 0uL)

    private fun stage(first: TurnActivity = turn()) = TurnStage(first) { time }

    /** Steps through [ms], as the panel does while something is under way. */
    private fun TurnStage.run(ms: Int) = repeat(ms / 10) {
        time += 10
        step()
    }

    @Test
    fun aCallOpensStaysAMomentAndLandsInItsBubble() {
        val stage = stage()
        stage.update(turn(call(1)))
        stage.run(1_000)
        assertEquals(1uL, stage.live?.id)
        stage.update(turn(call(1, ToolRowState.SUCCEEDED)))
        stage.run(3_000)
        assertNull(stage.live)
        assertEquals(1uL, stage.landing?.id)
        assertEquals(listOf(1), stage.bubbles.map { it.count })
        assertFalse("nothing more to come", stage.step())
    }

    @Test
    fun callsFasterThanTheViewShareOne() {
        val stage = stage()
        stage.update(turn(call(1)))
        stage.run(1_000)
        stage.update(turn(call(1), call(2, ToolRowState.SUCCEEDED), call(3, ToolRowState.FAILED)))
        stage.update(turn(call(1, ToolRowState.SUCCEEDED), call(2, ToolRowState.SUCCEEDED), call(3, ToolRowState.FAILED)))
        stage.run(3_000)
        assertEquals("one bubble for the first, one for the batch", listOf(1, 2), stage.bubbles.map { it.count })
        assertTrue(stage.bubbles.last().failed)
    }

    @Test
    fun anUpdateThatRepeatsACallShowsItOnce() {
        val stage = stage()
        repeat(3) { stage.update(turn(call(1, ToolRowState.SUCCEEDED))) }
        stage.run(3_000)
        assertEquals(1, stage.bubbles.size)
    }

    @Test
    fun theEndOfTheTurnClearsTheStage() {
        val stage = stage()
        stage.update(turn(call(1), call(2)))
        stage.run(1_000)
        stage.update(turn(call(1), call(2), call(3), phase = TurnPhase.STOPPED))
        assertNull(stage.live)
        assertEquals(3, stage.bubbles.sumOf { it.count })
        assertFalse(stage.step())
    }

    @Test
    fun aTurnThatIsOverStartsWithItsBubbles() {
        val stage = stage(turn(call(1, ToolRowState.SUCCEEDED), call(2), phase = TurnPhase.FINISHED))
        assertNull(stage.live)
        assertEquals(2, stage.bubbles.size)
    }

    @Test
    fun theHistorySaysWhatItLeavesOut() {
        assertEquals("3 earlier calls not shown", TurnWords.earlier(turn(call(1), all = 4)))
        assertEquals("1 earlier call not shown", TurnWords.earlier(turn(call(1), all = 2)))
        assertEquals(null, TurnWords.earlier(turn(call(1))))
    }

    @Test
    fun thePillSaysWhatWasDone() {
        val done = TurnPhase.FINISHED
        assertEquals("Read 2 files, edited 1", TurnWords.doing(turn(call(1), call(2), call(3, kind = ActivityKind.EDIT), phase = done, files = 1)))
        assertEquals("Ran 1 command", TurnWords.doing(turn(call(1, kind = ActivityKind.TERMINAL), phase = done)))
        // Parts of a longer turn wouldn't add up.
        assertEquals("80 tool calls", TurnWords.doing(turn(call(1), phase = done, all = 80)))
        assertEquals("0 tool calls", TurnWords.doing(turn(phase = done)))
        assertEquals("The beds are watered", TurnWords.doing(turn(phase = done, narration = "Finished: the beds are watered")))
        assertEquals("Waiting for you", TurnWords.doing(turn(phase = TurnPhase.WAITING, narration = "Looks around")))
        assertEquals("Looks around", TurnWords.doing(turn(narration = "Looks around")))
    }
}
