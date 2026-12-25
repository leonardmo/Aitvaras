package app.aitvaras.android

import app.aitvaras.android.session.PanelMemory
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

    private fun stage(first: TurnActivity = turn()) = TurnStage(first, now = { time })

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
    fun onlyWhatComesWhileItIsWatchedIsNew() {
        val stage = stage(turn(call(1, ToolRowState.SUCCEEDED)))
        assertFalse("it was there from the start", stage.isNew(stage.bubbles[0]))
        stage.update(turn(call(1, ToolRowState.SUCCEEDED), call(2, ToolRowState.SUCCEEDED)))
        while (stage.bubbles.size < 2) stage.run(10)
        assertTrue(stage.isNew(stage.bubbles[1]))
        time += 600
        assertFalse("nobody drew it in time", stage.isNew(stage.bubbles[1]))
    }

    @Test
    fun aRunningTurnRemembersHowItWasLeft() {
        val memory = PanelMemory()
        val turn = turn(call(1, ToolRowState.SUCCEEDED)).copy(startedMs = 1uL)
        time = 100
        val since = TurnStage(turn, memory) { time }.idleSince
        memory.opened(turn, true)
        time = 60_000
        assertEquals(true, memory.isOpen(turn))
        assertEquals("it still thinks", since, TurnStage(turn, memory) { time }.idleSince)
        // An earlier turn the user opens says nothing about the running one.
        memory.opened(turn.copy(phase = TurnPhase.FINISHED, startedMs = 0uL), false)
        assertEquals(true, memory.isOpen(turn))
        // Calls came meanwhile: they ended nobody knows when.
        assertEquals(60_000L, TurnStage(turn.copy(calls = 2u), memory) { time }.idleSince)
        val next = turn.copy(startedMs = 2uL)
        assertNull(memory.isOpen(next))
        TurnStage(next, memory) { time }
        assertEquals("a new turn starts as the pill", false, memory.isOpen(next))
    }

    /** The call that ran when the user left ended at a time nobody told. */
    @Test
    fun awayWhileACallEndsStartsThinkingAnew() {
        val memory = PanelMemory()
        TurnStage(turn(call(1, ToolRowState.SUCCEEDED), call(2)), memory) { time }
        time = 180_000
        assertEquals(180_000L, TurnStage(turn(call(1, ToolRowState.SUCCEEDED), call(2, ToolRowState.SUCCEEDED)), memory) { time }.idleSince)
    }

    /** A call that waited for approval landed already, but it is not over. */
    @Test
    fun awayWhileAnApprovedCallRunsStartsThinkingAnew() {
        val memory = PanelMemory()
        val stage = TurnStage(turn(call(1, ToolRowState.SUCCEEDED), call(2, ToolRowState.WAITING_FOR_APPROVAL)), memory) { time }
        stage.update(turn(call(1, ToolRowState.SUCCEEDED), call(2)))
        time = 180_000
        assertEquals(180_000L, TurnStage(turn(call(1, ToolRowState.SUCCEEDED), call(2, ToolRowState.SUCCEEDED)), memory) { time }.idleSince)
    }

    /** Too short for a live view, but thinking starts after it all the same. */
    @Test
    fun thinkingStartsAfterAQuickCall() {
        val stage = stage()
        time = 60_000
        stage.update(turn(call(1, ToolRowState.SUCCEEDED)))
        while (stage.bubbles.isEmpty()) stage.run(10)
        assertEquals(time, stage.idleSince)
    }

    /** Nobody saw it: the panel was the pill, or the chat was closed. */
    @Test
    fun aLandingNobodySawIsNotPlayedLater() {
        val stage = stage()
        stage.update(turn(call(1)))
        stage.run(1_000)
        stage.update(turn(call(1, ToolRowState.SUCCEEDED)))
        while (stage.landing == null) stage.run(10)
        assertTrue(stage.lands)
        time += 60_000
        assertFalse(stage.lands)
    }

    @Test
    fun aBubbleKeepsItsActionsGround() {
        val stage = stage()
        stage.update(turn(call(1, ToolRowState.SUCCEEDED, ActivityKind.TERMINAL), call(2, ToolRowState.SUCCEEDED)))
        stage.run(10)
        assertEquals("a mixed batch", false, stage.live?.dark)
        stage.run(3_000)
        assertEquals(listOf(true, false), stage.bubbles.map { it.dark })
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
