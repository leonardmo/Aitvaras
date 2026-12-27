package app.aitvaras.android

import app.aitvaras.android.session.UsageReading
import java.time.Instant
import java.time.ZoneOffset
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.aitvaras_viewmodels.UsageLimitView

class UsageReadingTest {
    private val now = Instant.parse("2026-03-04T12:00:00Z")
    private val hour = 3_600_000uL

    private fun fiveHour(percent: Int, resetsInHours: Double?): UsageReading {
        val resets = resetsInHours?.let { now.plusMillis((it * 3_600_000).toLong()).toEpochMilli().toULong() }
        return UsageReading.of(listOf(limit("5 hours", percent, resets, 5uL * hour)), now).single()
    }

    private fun limit(title: String, percent: Int, resets: ULong? = null, length: ULong? = null) =
        UsageLimitView(title, title, title, null, false, percent.toUByte(), resets, length)

    /** Also one Aitvaras doesn't know, under its own name, and two of the same name. */
    @Test
    fun theDetailsHaveEveryLimit() {
        val names = listOf("5 hours", "Week", "Opus, week", "Night shift", "Night shift")
        assertEquals(names, UsageReading.of(names.map { limit(it, 1) }, now).map { it.name })
        assertEquals(emptyList<UsageReading>(), UsageReading.of(emptyList(), now))
    }

    private fun reset(reading: UsageReading) = reading.resetText(now, ZoneOffset.UTC, Locale.GERMANY)

    @Test
    fun levelsFollowTheSharedLimits() {
        assertEquals(
            listOf(UsageReading.Level.Low, UsageReading.Level.Elevated, UsageReading.Level.Elevated, UsageReading.Level.High),
            listOf(49, 50, 84, 85).map { fiveHour(it, 1.0).level },
        )
    }

    @Test
    fun aPassedResetShowsNoOldNumber() {
        val reading = fiveHour(90, -1.0)
        assertNull(reading.percent)
        assertEquals("–", reading.text)
        assertEquals("No new numbers since the reset", reset(reading))
    }

    @Test
    fun saysWhenItResets() {
        assertEquals("Resets at 14:00", reset(fiveHour(10, 2.0)))
        assertEquals("Resets on Donnerstag at 14:00", reset(fiveHour(10, 26.0)))
        assertEquals("Reset time not reported", reset(fiveHour(10, null)))
    }

    @Test
    fun warnsOnlyWhenTheLimitComesBeforeTheReset() {
        // Half the window passed: 80% used runs out after another 37.5 minutes.
        assertEquals(
            "Ahead of pace: at this rate the limit is reached at about 12:35",
            fiveHour(80, 2.5).paceText(now, ZoneOffset.UTC, Locale.GERMANY),
        )
        assertNull(fiveHour(40, 2.5).paceText(now, ZoneOffset.UTC, Locale.GERMANY))
        assertNull(fiveHour(20, 4.9).paceText(now, ZoneOffset.UTC, Locale.GERMANY))
        assertNull(fiveHour(100, 2.5).paceText(now, ZoneOffset.UTC, Locale.GERMANY))
    }
}
