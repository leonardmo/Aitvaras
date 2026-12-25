package app.aitvaras.android

import androidx.compose.animation.core.TargetBasedAnimation
import androidx.compose.animation.core.VectorConverter
import app.aitvaras.tokens.AitvarasMotion
import app.aitvaras.tokens.AitvarasTokens
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The generated tracks run as the choreography says, also those that wait. */
class MotionTest {
    private fun run(track: AitvarasMotion.Track) = TargetBasedAnimation(track.spec<Float>(), Float.VectorConverter, 0f, 1f)

    @Test
    fun aSpringThatWaitsStartsLater() {
        val track = AitvarasMotion.Activity.NarrationLine.narrationNewOffsetY
        assertEquals(120, track.delay)
        val late = run(track)
        val plain = run(track.copy(delay = 0))
        assertEquals(0f, late.getValueFromNanos(119_000_000), 0f)
        for (ms in listOf(1L, 50, 300)) assertEquals(plain.getValueFromNanos(ms * 1_000_000), late.getValueFromNanos((ms + 120) * 1_000_000), 0.0001f)
        assertEquals(plain.durationNanos + 120_000_000, late.durationNanos)
        assertEquals(1f, late.getValueFromNanos(late.durationNanos), 0f)
    }

    @Test
    fun aFadeTakesItsTokens() {
        val fade = run(AitvarasMotion.Activity.LiveOpen.liveOpacity)
        assertEquals(0f, fade.getValueFromNanos(79_000_000), 0f)
        assertEquals((80 + AitvarasTokens.Duration.slow) * 1_000_000L, fade.durationNanos)
    }

    @Test
    fun theLandedViewGoesOnlyOnceItIsThere() {
        val moves = AitvarasMotion.Activity.LiveToToolbar
        assertTrue(run(moves.liveFrame).getValueFromNanos(moves.liveOpacity.delay * 1_000_000L) > 0.98f)
    }
}
