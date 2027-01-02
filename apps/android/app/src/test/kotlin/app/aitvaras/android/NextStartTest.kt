package app.aitvaras.android

import app.aitvaras.android.session.text
import java.time.Instant
import java.time.ZoneOffset
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.aitvaras_viewmodels.NextStart

/** The words of composer.md, "Starts by itself"; which of them is the core's (next_start.rs). */
class NextStartTest {
    @Test
    fun theWords() {
        val now = Instant.ofEpochSecond(1_800_000_000)
        fun text(start: NextStart) = start.text(now, ZoneOffset.UTC, Locale.UK)
        fun wakeUp(seconds: Long) = NextStart.WakeUp(now.plusSeconds(seconds).toEpochMilli().toULong())
        assertEquals("Continues by itself at 08:10", text(wakeUp(600)))
        assertEquals("Continues by itself on Saturday at 08:00", text(wakeUp(86_400)))
        assertEquals("Continues by itself soon", text(wakeUp(-60)))
        assertEquals(listOf("Waiting for a subchat", "Waiting for 3 subchats"), listOf(text(NextStart.Subchats(1u)), text(NextStart.Subchats(3u))))
        assertEquals("This chat doesn't start by itself.", text(NextStart.Never))
    }
}
