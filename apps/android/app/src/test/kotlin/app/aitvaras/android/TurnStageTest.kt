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
import uniffi.aitvaras_viewmodels.StuckKind
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase
import uniffi.aitvaras_viewmodels.TurnStuck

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

    /** Its view landed while it waited for the user; once allowed it runs in one again, and keeps its one bubble. */
    @Test
    fun anApprovedCallGetsItsViewAgain() {
        val memory = PanelMemory()
        val stage = TurnStage(turn(), memory) { time }
        stage.update(turn(call(1)))
        stage.run(1_000)
        stage.update(turn(call(1, ToolRowState.WAITING_FOR_APPROVAL)))
        stage.run(3_000)
        assertNull(stage.live)
        assertEquals(1, stage.bubbles.size)
        time += 60_000
        stage.update(turn(call(1)))
        stage.run(1_000)
        assertEquals(1uL, stage.live?.id)
        time += 180_000
        stage.update(turn(call(1, ToolRowState.FAILED)))
        stage.step()
        assertNull(stage.live)
        val ended = time
        assertEquals("thinking starts after it", ended, stage.idleSince)
        assertEquals(listOf(1 to true), stage.bubbles.map { it.count to it.failed })
        time += 5_000
        assertEquals(ended, TurnStage(turn(call(1, ToolRowState.FAILED)), memory) { time }.idleSince)
    }

    @Test
    fun aRefusedCallEndsWithTheAnswer() {
        val stage = stage(turn(call(1, ToolRowState.SUCCEEDED), call(2, ToolRowState.WAITING_FOR_APPROVAL)))
        time = 60_000
        stage.update(turn(call(1, ToolRowState.SUCCEEDED), call(2, ToolRowState.FAILED)))
        assertEquals(60_000L, stage.idleSince)
        assertFalse("nothing to show", stage.step())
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
    fun thePillSaysWhatItDoesNow() {
        assertNull("the title says it", TurnWords.doing(turn(phase = TurnPhase.WAITING, narration = "Looks around")))
        assertEquals("Looks around", TurnWords.doing(turn(narration = "Looks around")))
        val stuck = turn(narration = "Looks around").copy(stuck = TurnStuck(StuckKind.SILENT, 1_000uL, null))
        assertNull(TurnWords.doing(stuck))
        assertEquals("No sign of life for 2:14", TurnWords.title(stuck, 135_000))
        assertEquals("No network", TurnWords.title(stuck.copy(stuck = TurnStuck(StuckKind.SILENT, 1_000uL, "No network")), 135_000))
        assertEquals("over, nothing is stuck", "Stopped", TurnWords.title(stuck.copy(phase = TurnPhase.STOPPED), 135_000))
    }

    @Test
    fun aLongCallShowsHowLongItRuns() {
        val running = turn(call(1).copy(at = 5u), narration = "Looks around").copy(startedMs = 1_000uL)
        assertNull("not worth telling yet", TurnWords.runningCall(running, 15_000))
        assertEquals("Read: file 1" to "0:10", TurnWords.runningCall(running, 16_000))
        assertNull(TurnWords.runningCall(running.copy(phase = TurnPhase.WAITING), 60_000))
        assertNull("its time isn't known", TurnWords.runningCall(turn(call(1)), 60_000))
    }

    @Test
    fun callsSayWhatCameOfThem() {
        assertEquals("failed", TurnWords.outcome(call(1, ToolRowState.FAILED)))
        assertEquals("8 results", TurnWords.outcome(call(1, ToolRowState.SUCCEEDED).copy(result = "8 results")))
        assertNull(TurnWords.outcome(call(1, ToolRowState.SUCCEEDED)))
        assertEquals("Searched the web: file 1", TurnWords.label(call(1).copy(label = "Searched the web")))
        assertEquals("the last four that are over", listOf(2, 3, 4, 5), TurnWords.recentCalls(turn(*Array(6) { call(it + 1, if (it == 5) ToolRowState.RUNNING else ToolRowState.SUCCEEDED) })).map { it.seq.toInt() })
    }
}
