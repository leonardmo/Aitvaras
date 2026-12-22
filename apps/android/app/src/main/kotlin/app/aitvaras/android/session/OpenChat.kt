package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.TranscriptListener
import uniffi.aitvaras_viewmodels.TranscriptPatch

/**
 * The chat on screen: its transcript over the mesh, and what the user typed.
 * Closing it ends the subscription.
 */
class OpenChat(val id: String, val device: PairedDevice, main: CoroutineScope) {
    private var subscription: WindowScreenSubscription? = null
    val transcript = Transcript { subscription?.setWindow(it) }

    /** What isn't sent yet. Kept while the chat is open. */
    var draft by mutableStateOf("")

    /** A message is on its way; the field keeps its text until it arrived. */
    var sending by mutableStateOf(false)
        private set

    fun send(session: Session) {
        val text = draft.trim()
        if (text.isEmpty() || sending) return
        sending = true
        session.act {
            try {
                device.core.sendMessage(id, text)
                // What was typed meanwhile stays.
                if (draft.trim() == text) draft = ""
                transcript.toEnd()
            } finally {
                sending = false
            }
        }
    }

    /** The answers put into a card, by the request that asked. */
    private val inputs = mutableMapOf<String, CardInputs>()

    val summary: ChatSummary? get() = device.chats.rows.firstOrNull { it.id == id }

    init {
        subscription = device.core.subscribeTranscript(id, Transcript.tail, object : TranscriptListener {
            override fun onPatches(patches: List<TranscriptPatch>) {
                main.launch { transcript.apply(patches) }
            }
        })
    }

    fun inputs(request: String): CardInputs = inputs.getOrPut(request) { CardInputs() }

    suspend fun close() {
        subscription?.end()
        subscription = null
    }
}
