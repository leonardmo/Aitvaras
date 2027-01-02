package app.aitvaras.android

import androidx.compose.ui.graphics.Color
import app.aitvaras.android.ui.Today
import app.aitvaras.android.ui.activity.ActivityWords
import app.aitvaras.android.ui.chats.QuickHits
import app.aitvaras.android.ui.chats.around
import app.aitvaras.android.ui.chats.marked
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.ZoneId
import java.util.Locale

@RunWith(RobolectricTestRunner::class)
class QuickHitsTest {
    private val names = listOf("Garden plans", "Plant list", "Settings", "Server", "New project", "Plan the week", "Planets")

    private fun find(query: String) = QuickHits.matching(query, names) { it }

    @Test
    fun everyTypedWordStartsAWordOfTheTitle() {
        assertEquals(listOf("Garden plans", "Plant list", "Plan the week", "Planets"), find("plan"))
        assertEquals(listOf("Garden plans"), find(" PLAN  gar "))
        assertEquals(listOf("Settings", "Server"), find("se"))
    }

    @Test
    fun aMessageFindsNothing() {
        assertEquals(emptyList<String>(), find(""))
        assertEquals(emptyList<String>(), find("   "))
        assertEquals(emptyList<String>(), find("plan the garden for next week"))
        assertEquals(emptyList<String>(), find("(["))
    }

    @Test
    fun everyMatchIsMarked() {
        assertEquals(listOf(0 to 3, 8 to 11), marked("The and the", "the", Color.Red).spanStyles.map { it.start to it.end })
        assertEquals(0, marked("The", "", Color.Red).spanStyles.size)
        assertEquals(0, marked("", "the", Color.Red).spanStyles.size)
    }

    @Test
    fun theLineOfAHitStartsShortlyBeforeTheMatch() {
        assertEquals("Merge it now", around("Merge\n it  now", "merge"))
        assertEquals("…time for the merge queue", around("The script waits a long time for the merge queue", "MERGE"))
        assertEquals("…merge", around("averyveryverylongtokenwithout-merge", "merge"))
        assertEquals("nothing here", around("nothing here", "merge"))
    }

    @Test
    fun aWaitingCardNamesItsDevice() {
        assertEquals("Website on Server", ActivityWords.place("Website", null, "Server"))
        assertEquals("Website, Draft release notes, on Server", ActivityWords.place("Website", "Draft release notes", "Server"))
        assertEquals("on Server", ActivityWords.place(null, null, "Server"))
    }

    @Test
    fun anActivityLineReadsAsOne() {
        assertEquals("Fix the test, Website, ran automatically", ActivityWords.line("Fix the test", "Website", "Ran automatically"))
        assertEquals("Website, ran automatically", ActivityWords.line(null, "Website", "Ran automatically"))
        assertEquals("Ran automatically", ActivityWords.line(null, null, "Ran automatically"))
        // What was answered for each of the user's servers (D42) stays as the core words it.
        assertEquals(
            "Website, ran after you chose on Phone: “home” look and change, “backup” not allowed",
            ActivityWords.line(null, "Website", "Ran after you chose on Phone: “home” look and change, “backup” not allowed"),
        )
    }

    @Test
    fun activityIsGroupedByTheDayOfThePhone() {
        val zone = ZoneId.of("Europe/Berlin")
        fun ms(month: Int, day: Int, hour: Int, year: Int = 2026) = LocalDateTime.of(year, month, day, hour, 0).atZone(zone).toInstant().toEpochMilli()
        fun day(at: Long) = ActivityWords.day(at, Today(LocalDate.of(2026, 12, 22), zone), Locale.US)
        assertEquals("Today", day(ms(12, 22, 0)))
        assertEquals("Yesterday", day(ms(12, 21, 23)))
        assertEquals("Sunday, December 20", day(ms(12, 20, 12)))
        assertEquals("December 20, 2025", day(ms(12, 20, 12, 2025)))
    }

    @Test
    fun onlyRowsOfTheLogHaveANumber() {
        assertEquals(41uL, ActivityWords.seq("day Sunday, December 20 41"))
        assertNull(ActivityWords.seq("day Today title"))
        assertNull(ActivityWords.seq("hits 41"))
        assertNull(ActivityWords.seq(41L))
    }
}
