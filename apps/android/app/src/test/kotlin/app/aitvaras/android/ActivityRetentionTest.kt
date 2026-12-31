package app.aitvaras.android

import androidx.compose.foundation.layout.Column
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.memory.MemoryLine
import app.aitvaras.android.ui.settings.ActivityRetention
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.MemoryActorView
import uniffi.aitvaras_viewmodels.MemoryRow
import uniffi.aitvaras_viewmodels.MemorySection
import uniffi.aitvaras_viewmodels.MemoryStateView

/** Clearing old activity, and where a memory comes from (#534). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class ActivityRetentionTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })

    @Test
    fun nothingIsClearedBeforeTheUserSaysSo() {
        compose.setContent { AitvarasTheme(dark = false) { Column { ActivityRetention(session.activityClearing) } } }
        compose.onNodeWithText("30 days").performClick()
        compose.onNodeWithText("90 days").performClick()
        compose.onNodeWithText("Clear…").performClick()
        compose.waitForIdle()
        assertEquals(90u, phone.clearingDays)
        compose.onNodeWithText("Clear…").assertIsNotEnabled()
        phone.clearer.confirm("card", "Clear 12 entries older than 90 days")
        compose.onNodeWithText("Clear 12 entries older than 90 days").assertExists()
        assertEquals(emptyList<Any>(), phone.answers)
        compose.onNodeWithText("Clear Entries").performClick()
        compose.waitForIdle()
        assertEquals(listOf("card" to true), phone.answers)
        phone.cleared.complete(12uL)
        compose.onNodeWithText("Cleared 12 entries.").assertExists()
        compose.onNodeWithText("Clear…").assertIsEnabled()
    }

    @Test
    fun aNoAndAnErrorClearNothing() {
        val clearing = session.activityClearing
        clearing.start(7u)
        phone.clearer.confirm("card", "Clear?")
        clearing.answer(false)
        assertEquals(listOf("card" to false), phone.answers)
        phone.cleared.complete(null)
        assertNull(clearing.result)
        assertEquals(false, clearing.busy)
        // A question that comes too late asks nothing.
        phone.clearer.confirm("late", "Clear?")
        assertNull(clearing.question)
        phone.cleared = CompletableDeferred<ULong?>().also { it.completeExceptionally(IllegalStateException("x")) }
        clearing.start(7u)
        assertEquals(false, clearing.busy)
        assertEquals(true, clearing.result?.isNotBlank())
        assertNull(session.lastError)
    }

    @Test
    fun everyMemoryNamesItsSource() {
        val memory = MemoryRow("m", "Tea", "Green", null, null, MemoryActorView.You, 0uL, 0uL, null, null, MemoryStateView.Active, false, false)
        compose.setContent { AitvarasTheme(dark = false) { MemoryLine(memory, MemorySection.entries.first { it != MemorySection.ALWAYS_KNOWN }, {}, {}, {}) } }
        compose.onNodeWithText("You added it, ", substring = true).assertExists()
    }
}
