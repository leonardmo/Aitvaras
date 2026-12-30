package app.aitvaras.android.session

import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/**
 * News of chats that waits while the user is active on another device (D39). The core says when it is time; until then newer
 * news of a chat takes the place of the older, and a settled chat posts nothing. Used on the main thread only.
 */
class HeldNews(
    private val main: CoroutineScope,
    /** Returns when it is time to notify about a chat on this device; false: never. */
    private val time: suspend (String) -> Boolean,
    /** Keeps the phone awake until the result is called. */
    private val stayAwake: () -> () -> Unit,
) {
    private class Held(var post: () -> Unit) {
        lateinit var job: Job
    }

    private val held = mutableMapOf<Pair<String, String>, Held>()

    fun post(device: String, chat: String, post: () -> Unit) {
        val key = device to chat
        // It waits since the first news, or a busy chat would put it off for good.
        held[key]?.let {
            it.post = post
            return
        }
        val one = Held(post)
        held[key] = one
        one.job = main.launch {
            val sleep = stayAwake()
            try {
                val now = try {
                    time(device)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    // When in doubt the user hears of it.
                    true
                }
                if (now && held[key] === one) one.post()
            } finally {
                if (held[key] === one) held.remove(key)
                sleep()
            }
        }
    }

    /** The chat was answered or looked at. */
    fun settle(device: String, chat: String) {
        held.remove(device to chat)?.job?.cancel()
    }
}
