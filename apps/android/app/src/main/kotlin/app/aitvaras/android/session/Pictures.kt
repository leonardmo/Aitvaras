package app.aitvaras.android.session

import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_viewmodels.ImageSource

/** How far a picture of a chat on another device is; one nobody asked for has no state. */
sealed interface PictureState {
    data object Loading : PictureState

    /** [path]: the copy on this phone. */
    data class Here(val path: String) : PictureState
    data class Failed(val why: String) : PictureState
}

/** The picture [source] of row [seq] in [chat]. */
data class PictureKey(val chat: String, val seq: ULong, val source: ImageSource.Elsewhere)

/**
 * The pictures that came from other devices (transcript-and-cards.md, "Code
 * and pictures"). Rows come and go with scrolling; this keeps them from asking
 * twice.
 */
class Pictures(private val main: CoroutineScope) {
    private val states = mutableStateMapOf<PictureKey, PictureState>()

    operator fun get(key: PictureKey): PictureState? = states[key]

    /**
     * Brings it here unless it is here or on its way; it goes on when its row is
     * gone. One that didn't come waits until the user [asked] again.
     */
    fun bring(key: PictureKey, asked: Boolean, fetch: suspend (asked: Boolean) -> String) {
        if (states[key].let { it is PictureState.Loading || it is PictureState.Here || it != null && !asked }) return
        states[key] = PictureState.Loading
        main.launch {
            try {
                states[key] = PictureState.Here(fetch(asked))
            } catch (error: kotlinx.coroutines.CancellationException) {
                states.remove(key)
                throw error
            } catch (error: Exception) {
                states[key] = PictureState.Failed(error.words())
            }
        }
    }

    /** The copy can't be drawn: the cache may have made room for others since. */
    fun unreadable(key: PictureKey) {
        states[key] = PictureState.Failed("The picture couldn't be read.")
    }
}

/** What a row can do about a picture that is on the device that runs the chat. */
class PictureOffer(
    private val pictures: Pictures, private val key: PictureKey, private val fetch: suspend (asked: Boolean) -> String,
    /** Opens the one that is here, given its path. */
    val open: (String) -> Unit,
) {
    val state get() = pictures[key]
    fun bring(asked: Boolean) = pictures.bring(key, asked, fetch)
    fun unreadable() = pictures.unreadable(key)
}
