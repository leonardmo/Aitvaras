package app.aitvaras.android

import app.aitvaras.android.device.Trust
import app.aitvaras.android.device.UserCheck
import app.aitvaras.android.device.UserCheckResult
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Nobody but the user lets a device in (devices-and-sync.md, D35). */
class TrustTest {
    private var ran = 0
    private val asked = mutableListOf<String>()
    private val problems = mutableListOf<String>()

    private fun trust(answer: UserCheckResult) = Trust(UserCheck { asked += it; answer }) { problems += it }

    private val steps: List<suspend Trust.() -> Boolean> = listOf(
        { pair { ran++ } }, { showCode { ran++ } }, { letIn("“Laptop”") { ran++ } }, { setAccess("this phone", "Server", allow = true) { ran++ } },
    )

    @Test
    fun nothingHappensWithoutTheUsersCheck() = runTest {
        for (step in steps) {
            assertFalse(trust(UserCheckResult.Cancelled).step())
            assertFalse(trust(UserCheckResult.Failed("No lock")).step())
        }
        assertEquals(0, ran)
        assertEquals(steps.map { "No lock" }, problems)
    }

    @Test
    fun eachStepAsksAgain() = runTest {
        val trust = trust(UserCheckResult.Confirmed)
        repeat(2) { for (step in steps) assertTrue(trust.step()) }
        assertEquals(8, ran)
        assertEquals(8, asked.size)
    }

    @Test
    fun takingAccessAwayAsksNothing() = runTest {
        assertTrue(trust(UserCheckResult.Cancelled).setAccess("this phone", "Server", allow = false) { ran++ })
        assertEquals(1, ran)
        assertEquals(emptyList<String>(), asked)
    }
}
