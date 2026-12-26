package app.aitvaras.android

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Intent
import android.os.Process
import app.aitvaras.android.device.Crashes
import app.aitvaras.android.device.Reopen
import java.util.concurrent.TimeUnit
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowActivityManager

/** After a crash the app opens again, not in a loop, and says so until the user has read it (android.md, "When something goes wrong"). */
@RunWith(RobolectricTestRunner::class)
class CrashesTest {
    private val app = RuntimeEnvironment.getApplication()
    private val android = Thread.getDefaultUncaughtExceptionHandler()
    private var now = 1_000_000_000L
    private fun crashes() = Crashes(app) { now }

    @After
    fun end() = Thread.setDefaultUncaughtExceptionHandler(android)

    private fun ended(reason: Int, at: Long = now, process: String = app.packageName, pid: Int = 7) =
        shadowOf(app.getSystemService(ActivityManager::class.java)).addApplicationExitInfo(
            ShadowActivityManager.ApplicationExitInfoBuilder.newBuilder().setProcessName(process).setPid(pid).setReason(reason).setTimestamp(at).build(),
        )

    @Test
    fun aCrashIsToldUntilItIsRead() {
        ended(ApplicationExitInfo.REASON_CRASH, at = now - 5)
        assertFalse("before this version was installed", crashes().untold)
        for (reason in listOf(ApplicationExitInfo.REASON_CRASH, ApplicationExitInfo.REASON_CRASH_NATIVE)) {
            now += 1_000
            ended(reason)
            assertTrue(crashes().untold)
            assertTrue("not read yet", crashes().untold)
            now += 1_000
            crashes().told()
            assertFalse(crashes().untold)
        }
    }

    @Test
    fun otherEndsAreNoCrash() {
        crashes()
        now += 1_000
        for (reason in listOf(
            ApplicationExitInfo.REASON_USER_REQUESTED, ApplicationExitInfo.REASON_LOW_MEMORY, ApplicationExitInfo.REASON_SIGNALED,
            ApplicationExitInfo.REASON_ANR, ApplicationExitInfo.REASON_EXIT_SELF,
        )) ended(reason)
        ended(ApplicationExitInfo.REASON_CRASH, process = "${app.packageName}:reopen")
        assertFalse(crashes().untold)
    }

    /** The error still reaches Android, which ends the app and keeps the record. */
    private fun crash(visible: () -> Boolean): Intent? {
        var reached = 0
        Thread.setDefaultUncaughtExceptionHandler { _, _ -> reached++ }
        crashes().reopenAfterCrash(visible)
        Thread.getDefaultUncaughtExceptionHandler()!!.uncaughtException(Thread.currentThread(), IllegalStateException("on purpose"))
        assertEquals(1, reached)
        return shadowOf(app).nextStartedActivity
    }

    @Test
    fun itOpensAgainOnceInTenMinutesAndOnlyFromTheScreen() {
        assertNull(crash { false })
        assertEquals(Reopen::class.java.name, crash { true }?.component?.className)
        now += 9 * 60_000
        assertNull("no loop", crash { true })
        now += 2 * 60_000
        assertEquals(Reopen::class.java.name, crash { true }?.component?.className)
        now -= 60 * 60_000
        assertEquals("the clock was set back", Reopen::class.java.name, crash { true }?.component?.className)
        now += 60 * 60_000
        assertNull("a failing handler hides nothing", crash { error("on purpose") })
    }

    @Test
    fun itWaitsForTheEndOfTheCrashedProcess() {
        val main = shadowOf(app.mainLooper)
        val reopen = Robolectric.buildActivity(Reopen::class.java, Reopen.intent(app).also { it.putExtra("ended", 7) }).create().get()
        main.idleFor(1, TimeUnit.SECONDS)
        assertNull(shadowOf(app).nextStartedActivity)
        ended(ApplicationExitInfo.REASON_CRASH)
        main.idleFor(1, TimeUnit.SECONDS)
        assertEquals(MainActivity::class.java.name, shadowOf(app).nextStartedActivity?.component?.className)
        assertTrue(reopen.isFinishing)
    }

    @Test
    fun anOldProcessThatHangsIsEnded() {
        Robolectric.buildActivity(Reopen::class.java, Reopen.intent(app).also { it.putExtra("ended", 8) }).create()
        shadowOf(app.mainLooper).idleFor(4, TimeUnit.SECONDS)
        assertTrue(org.robolectric.shadows.ShadowProcess.wasKilled(8))
        assertFalse(org.robolectric.shadows.ShadowProcess.wasKilled(Process.myPid()))
        assertEquals(MainActivity::class.java.name, shadowOf(app).nextStartedActivity?.component?.className)
    }
}
