package app.aitvaras.android

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Intent
import android.os.Process
import app.aitvaras.android.device.Crashes
import app.aitvaras.android.device.Reopen
import java.io.File
import java.util.concurrent.TimeUnit
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowActivityManager
import org.robolectric.shadows.ShadowApplication
import org.robolectric.shadows.ShadowProcess

/** After a crash the app opens again, not in a loop, and says so until the user has read it (android.md, "When something goes wrong"). */
@RunWith(RobolectricTestRunner::class)
class CrashesTest {
    private val app = RuntimeEnvironment.getApplication()
    private val android = Thread.getDefaultUncaughtExceptionHandler()
    private var now = 1_000_000_000L
    private fun crashes() = Crashes(app) { now }

    private val runs = Reopen.runs

    @After
    fun end() {
        Thread.setDefaultUncaughtExceptionHandler(android)
        Reopen.runs = runs
    }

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
        now += 60_000
        assertEquals("Android didn't let it start, so it doesn't count", Reopen::class.java.name, crash { true }?.component?.className)
        crashes().reopened()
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
        var alive = true
        Reopen.runs = { alive && it == 7 }
        assertTrue(crashes().mayReopen())
        val reopen = Robolectric.buildActivity(Reopen::class.java, Reopen.intent(app).also { it.putExtra("ended", 7) }).create().get()
        assertFalse("it counts from now on", Crashes(app).mayReopen())
        // Android has listed the crash, and still shows its own dialog over the process.
        ended(ApplicationExitInfo.REASON_CRASH)
        shadowOf(app.mainLooper).idleFor(1, TimeUnit.SECONDS)
        assertNull(shadowOf(app).nextStartedActivity)
        alive = false
        shadowOf(app.mainLooper).idleFor(300, TimeUnit.MILLISECONDS)
        assertNull("Android may not have noticed yet", shadowOf(app).nextStartedActivity)
        shadowOf(app.mainLooper).idleFor(1, TimeUnit.SECONDS)
        assertEquals(MainActivity::class.java.name, shadowOf(app).nextStartedActivity?.component?.className)
        assertTrue(reopen.isFinishing)
        assertFalse(ShadowProcess.wasKilled(7))
    }

    @Test
    fun anOldProcessThatHangsIsEnded() {
        Reopen.runs = { !ShadowProcess.wasKilled(it) }
        Robolectric.buildActivity(Reopen::class.java, Reopen.intent(app).also { it.putExtra("ended", 8) }).create()
        shadowOf(app.mainLooper).idleFor(4, TimeUnit.SECONDS)
        assertTrue(ShadowProcess.wasKilled(8))
        assertFalse(ShadowProcess.wasKilled(Process.myPid()))
        assertEquals(MainActivity::class.java.name, shadowOf(app).nextStartedActivity?.component?.className)
    }

    /** Nothing would stop a loop then. */
    @Test
    fun aReopeningThatCantBeWrittenDownDoesntHappen() {
        Reopen.runs = { false }
        val folder = File(app.dataDir, "shared_prefs")
        folder.deleteRecursively()
        folder.writeText("in the way")
        val reopen = Robolectric.buildActivity(Reopen::class.java, Reopen.intent(app)).create().get()
        shadowOf(app.mainLooper).idleFor(10, TimeUnit.SECONDS)
        assertTrue(reopen.isFinishing)
        assertNull(shadowOf(app).nextStartedActivity)
        folder.delete()
    }

    /** Two processes with one database: the second would find it in use, or take the lock from the app. */
    @Test
    fun theProcessThatOpensTheAppNeverOpensTheCore() {
        fun started(process: String): AitvarasApp {
            ShadowApplication.setProcessName(process)
            return attachedApp().also { it.onCreate() }
        }
        val before = Thread.getDefaultUncaughtExceptionHandler()
        started("${app.packageName}:reopen")
        assertSame(before, Thread.getDefaultUncaughtExceptionHandler())
        started(app.packageName)
        assertNotSame(before, Thread.getDefaultUncaughtExceptionHandler())
    }
}
