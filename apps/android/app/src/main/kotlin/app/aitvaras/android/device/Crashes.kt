package app.aitvaras.android.device

import android.app.Activity
import android.app.ActivityManager
import android.app.Application
import android.app.ApplicationExitInfo
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import app.aitvaras.android.MainActivity

/**
 * What the app does about its own crashes: it opens again by itself where
 * Android allows it, and knows about a crash the user hasn't been told of
 * (android.md, "When something goes wrong"). Android keeps the list of how the
 * app ended, so that covers errors in native code too.
 */
class Crashes(private val context: Context, private val now: () -> Long = System::currentTimeMillis) {
    private val kept = context.getSharedPreferences("crashes", Context.MODE_PRIVATE)

    init {
        // A new installation tells of nothing that was before it.
        if (!kept.contains(TOLD)) told()
    }

    /** The app crashed since the user last heard of it. */
    val untold: Boolean
        get() {
            val told = kept.getLong(TOLD, 0)
            return exits(0).any { it.processName == context.packageName && it.timestamp > told && it.reason in CRASHES }
        }

    /** The user has read it. */
    fun told() = kept.edit().putLong(TOLD, now()).apply()

    private fun exits(pid: Int): List<ApplicationExitInfo> = try {
        context.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(context.packageName, pid, 0)
    } catch (_: RuntimeException) {
        emptyList()
    }

    /** Android knows how the process [pid] ended, so it has. */
    fun hasEnded(pid: Int) = exits(pid).isNotEmpty()

    /** Opens the app again after an error nothing caught, if [visible] says that the user was looking at it. */
    fun reopenAfterCrash(visible: () -> Boolean) {
        val android = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            try {
                if (visible() && mayReopen()) context.startActivity(Reopen.intent(context))
            } catch (_: Throwable) {
                // The app ends either way, and says so the next time.
            } finally {
                android?.uncaughtException(thread, error)
            }
        }
    }

    /** Not in a loop: only once in ten minutes. */
    internal fun mayReopen(): Boolean {
        val last = kept.getLong(REOPENED, 0)
        val now = now()
        // A clock that was set back must not switch it off for long.
        if (now - last in 0 until AGAIN_MS) return false
        // Written at once: the process is about to end.
        return kept.edit().putLong(REOPENED, now).commit()
    }

    private companion object {
        const val TOLD = "told"
        const val REOPENED = "reopened"
        const val AGAIN_MS = 10 * 60_000L
        val CRASHES = setOf(ApplicationExitInfo.REASON_CRASH, ApplicationExitInfo.REASON_CRASH_NATIVE)
    }
}

/**
 * Runs in a process of its own, because the crashed one can't open anything
 * once it has ended: it waits for that end, then opens the app.
 */
class Reopen : Activity() {
    private val main = Handler(Looper.getMainLooper())
    private val until = SystemClock.elapsedRealtime() + LONGEST_MS

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        wait(intent.getIntExtra(ENDED, 0))
    }

    private fun wait(pid: Int) {
        val ended = pid == 0 || Crashes(this).hasEnded(pid)
        if (!ended && SystemClock.elapsedRealtime() < until) {
            main.postDelayed({ wait(pid) }, STEP_MS)
            return
        }
        // Android shows its own dialog first when an app crashes repeatedly, and keeps the process meanwhile.
        if (!ended) Process.killProcess(pid)
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK))
        finish()
    }

    override fun onDestroy() {
        main.removeCallbacksAndMessages(null)
        super.onDestroy()
    }

    companion object {
        private const val ENDED = "ended"
        private const val STEP_MS = 50L
        private const val LONGEST_MS = 3_000L

        internal fun intent(context: Context) = Intent(context, Reopen::class.java).putExtra(ENDED, Process.myPid())
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)

        /** This process only opens the app: it must not open the core. */
        fun isThisProcess() = Application.getProcessName().endsWith(":reopen")
    }
}
