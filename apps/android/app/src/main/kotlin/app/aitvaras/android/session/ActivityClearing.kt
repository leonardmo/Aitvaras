package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.text.NumberFormat
import uniffi.aitvaras_ffi.ActivityClearListener

/**
 * Clearing old entries of a device's activity log, this phone's without a [device]. That device asks first, with a card of
 * its own. Used on the main thread only.
 */
class ActivityClearing(private val session: Session, private val device: PairedDevice? = null) {
    data class Question(val card: String, val summary: String)

    var question by mutableStateOf<Question?>(null)
        private set
    var busy by mutableStateOf(false)
        private set

    /** How it went, until the next time; while there is a [question], why the yes to it didn't arrive. */
    var result by mutableStateOf<String?>(null)
        private set

    fun start(days: UInt) {
        if (busy) return
        busy = true
        result = null
        noting {
            try {
                // Null when the user said no.
                val asks = object : ActivityClearListener {
                    override fun confirm(cardId: String, summary: String) = session.onMain { if (busy) question = Question(cardId, summary) }
                }
                val removed = (if (device != null) device.core.clearActivity(days, asks) else session.core.clearActivity(days, asks)) ?: return@noting
                result = when (removed) {
                    0uL -> "No entries were old enough to clear."
                    1uL -> "Cleared 1 entry."
                    else -> "Cleared ${NumberFormat.getIntegerInstance().format(removed.toLong())} entries."
                }
            } finally {
                busy = false
                question = null
            }
        }
    }

    fun answer(clear: Boolean) {
        val asked = question ?: return
        question = null
        noting {
            try {
                when {
                    device == null -> if (clear) session.core.approve(asked.card, false) else session.core.deny(asked.card, null)
                    clear -> device.core.approve(asked.card, false)
                    else -> device.core.deny(asked.card, null)
                }
            } catch (error: Exception) {
                // The card still waits there, and it is shown only once. After a no nothing is cleared, so it may go.
                if (busy && clear) question = asked
                throw error
            }
        }
    }

    private fun noting(work: suspend () -> Unit) = session.act {
        try {
            work()
        } catch (error: kotlinx.coroutines.CancellationException) {
            throw error
        } catch (error: Exception) {
            result = error.words()
        }
    }

    companion object {
        val AGES = listOf(7u, 30u, 90u, 365u)
    }
}
