package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.aitvaras_viewmodels.OpenException

/** Why the app didn't start, in the words of its page (android.md, "When something goes wrong"). */
data class StartProblem(val title: String, val text: String, val detail: String? = null, val canTryAgain: Boolean = true) {
    companion object {
        fun of(error: Throwable): StartProblem = when (error) {
            is OpenException.AlreadyRunning -> StartProblem("Aitvaras is open already", "Its last run hasn't ended yet. Try again in a moment.")
            is OpenException.NewerData -> StartProblem("Your data is from a newer version", error.text, canTryAgain = false)
            is OpenException.NoBackup -> of("Aitvaras couldn't back up your data", error.text)
            is OpenException.UpdateFailed -> of("Aitvaras couldn't update your data", error.text)
            is OpenException.Failed -> of(FAILED, error.text)
            is LinkageError -> StartProblem(FAILED, "A part of Aitvaras is missing or doesn't fit this phone. Install the app again; that keeps your data if you don't remove it first.", generateSequence<Throwable>(error) { it.cause }.firstNotNullOfOrNull { it.message }, canTryAgain = false)
            else -> of(FAILED, error.words())
        }

        private const val FAILED = "Aitvaras couldn't start"

        /** The core's first paragraph is the sentence for the user, the cause is below it. */
        private fun of(title: String, message: String): StartProblem {
            val parts = message.split("\n\n", limit = 2)
            return StartProblem(title, parts[0], parts.getOrNull(1))
        }
    }
}

/** Opens the app's data, again as often as the user asks. A failure never ends the app. */
class Start<T : Any>(private val main: CoroutineScope, private val open: suspend () -> T, private val opened: (T) -> Unit) {
    var problem by mutableStateOf<StartProblem?>(null)
        private set

    /** The user pressed Try Again. */
    var triesAgain by mutableStateOf(false)
        private set

    fun begin() {
        main.launch { attempt() }
    }

    fun tryAgain() {
        if (triesAgain || problem == null) return
        triesAgain = true
        problem = null
        main.launch {
            // So that a second failure doesn't look like a button that does nothing.
            delay(SHOWS_MS)
            attempt()
            triesAgain = false
        }
    }

    private suspend fun attempt() {
        val result = try {
            open()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            problem = StartProblem.of(error)
            return
        } catch (error: LinkageError) {
            // The core's library doesn't fit this phone or is damaged.
            problem = StartProblem.of(error)
            return
        }
        opened(result)
    }

    private companion object {
        const val SHOWS_MS = 500L
    }
}
