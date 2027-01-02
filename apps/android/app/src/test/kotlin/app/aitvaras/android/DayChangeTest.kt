package app.aitvaras.android

import android.content.Intent
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.activity.ActivityScreen
import java.time.LocalDateTime
import java.time.ZoneId
import java.util.TimeZone
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.ActivityOutcome
import uniffi.aitvaras_viewmodels.ActivityPatch
import uniffi.aitvaras_viewmodels.ActivityRow

/** The activity page while the day changes. */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class DayChangeTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val session = Session(SilentCore(), PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })
    private val before = TimeZone.getDefault()

    // Midnight here isn't midnight in UTC.
    @Before
    fun elsewhere() = TimeZone.setDefault(TimeZone.getTimeZone("Europe/Berlin"))

    @After
    fun back() = TimeZone.setDefault(before)

    private fun ms(hour: Int, minute: Int, day: Int = 22) = LocalDateTime.of(2026, 12, day, hour, minute).atZone(ZoneId.of("Europe/Berlin")).toInstant().toEpochMilli()

    private fun system(action: String) {
        app.sendBroadcast(Intent(action))
        compose.waitForIdle()
    }

    @Test
    fun todayBecomesYesterdayAtMidnight() {
        var now = ms(23, 59)
        session.activity.apply(listOf(ActivityPatch.Reset(listOf(row(1uL, ms(12, 0))), 1uL, 0uL)))
        compose.setContent { AitvarasTheme(dark = false) { ActivityScreen(session) { now } } }
        compose.onNodeWithText("Today").assertExists()

        now = ms(0, 0, day = 23)
        system(Intent.ACTION_TIME_TICK)
        compose.onNodeWithText("Yesterday").assertExists()
        compose.onNodeWithText("Today").assertDoesNotExist()
    }

    @Test
    fun anEntryStaysOpenOverMidnight() {
        var now = ms(23, 59)
        session.activity.apply(listOf(ActivityPatch.Reset(listOf(row(1uL, ms(12, 0), "make test")), 1uL, 0uL)))
        compose.setContent { AitvarasTheme(dark = false) { ActivityScreen(session) { now } } }
        compose.onNodeWithText("Entry 1").performClick()
        compose.onNodeWithText("make test", substring = true).assertExists()

        now = ms(0, 0, day = 23)
        system(Intent.ACTION_TIME_TICK)
        compose.onNodeWithText("Yesterday").assertExists()
        compose.onNodeWithText("make test", substring = true).assertExists()
    }

    @Test
    fun theUserSetsTheClock() {
        var now = ms(12, 0)
        session.activity.apply(listOf(ActivityPatch.Reset(listOf(row(1uL, ms(12, 0))), 1uL, 0uL)))
        compose.setContent { AitvarasTheme(dark = false) { ActivityScreen(session) { now } } }
        now = ms(12, 0, day = 23)
        system(Intent.ACTION_TIME_CHANGED)
        compose.onNodeWithText("Yesterday").assertExists()
    }

    @Test
    fun anotherTimeZoneHasAnotherDay() {
        session.activity.apply(listOf(ActivityPatch.Reset(listOf(row(1uL, ms(23, 30))), 1uL, 0uL)))
        compose.setContent { AitvarasTheme(dark = false) { ActivityScreen(session) { ms(0, 30, day = 23) } } }
        compose.onNodeWithText("Yesterday").assertExists()

        TimeZone.setDefault(TimeZone.getTimeZone("Asia/Tokyo"))
        system(Intent.ACTION_TIMEZONE_CHANGED)
        compose.onNodeWithText("Today").assertExists()
    }

    @Test
    fun anEntryOfTheSameDayShowsTheNewZonesTime() {
        session.activity.apply(listOf(ActivityPatch.Reset(listOf(row(1uL, ms(14, 5))), 1uL, 0uL)))
        compose.setContent { AitvarasTheme(dark = false) { ActivityScreen(session) { ms(15, 0) } } }
        compose.onNodeWithText("2:05", substring = true).assertExists()

        TimeZone.setDefault(TimeZone.getTimeZone("Europe/London"))
        system(Intent.ACTION_TIMEZONE_CHANGED)
        compose.onNodeWithText("1:05", substring = true).assertExists()
    }

    private fun row(seq: ULong, at: Long, detail: String? = null) = ActivityRow(seq, "id-$seq", "Bash", "Entry $seq", detail, emptyList(), ActivityOutcome.SUCCEEDED, "Ran", null, null, at.toULong())
}
