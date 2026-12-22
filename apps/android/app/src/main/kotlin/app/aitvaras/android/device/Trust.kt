package app.aitvaras.android.device

import androidx.fragment.app.FragmentActivity

/** Asks the user in person; tests use a fake. */
fun interface UserCheck {
    suspend fun confirm(title: String): UserCheckResult
}

/**
 * Everything that lets a device in, or lets it do more. Each needs the user's
 * check, every time (devices-and-sync.md, "Adding a device"; D35), and the
 * work runs only after it. [problem] hears why a check failed.
 */
class Trust(private val check: UserCheck, private val problem: (String) -> Unit) {
    constructor(activity: FragmentActivity, problem: (String) -> Unit) : this(UserCheck { activity.confirmUser(it) }, problem)

    /** Whether the user confirmed and [work] ran. */
    private suspend fun checked(title: String, work: suspend () -> Unit): Boolean {
        when (val answer = check.confirm(title)) {
            UserCheckResult.Confirmed -> work()
            UserCheckResult.Cancelled -> return false
            is UserCheckResult.Failed -> {
                problem(answer.why)
                return false
            }
        }
        return true
    }

    suspend fun pair(work: suspend () -> Unit) = checked("Pair this phone with another device", work)

    suspend fun showCode(work: suspend () -> Unit) = checked("Show a code that adds a device", work)

    suspend fun letIn(name: String, work: suspend () -> Unit) = checked("Let $name join your devices", work)

    /** Taking access away needs no check. */
    suspend fun setAccess(who: String, device: String, allow: Boolean, work: suspend () -> Unit): Boolean {
        if (allow) return checked("Let $who use “$device”", work)
        work()
        return true
    }
}
