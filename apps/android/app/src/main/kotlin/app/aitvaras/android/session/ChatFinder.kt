package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.aitvaras_viewmodels.ChatMatches
import uniffi.aitvaras_viewmodels.ChatSearch

/**
 * Search over the chats and copies on this phone, or in one of them
 * (chat.md, "Find and search"). The query never leaves the phone.
 */
class ChatFinder(
    private val chat: String?,
    private val main: CoroutineScope,
    private val jump: (ULong) -> Unit = {},
    private val find: suspend (ChatSearch) -> List<ChatMatches>,
) {
    var query by mutableStateOf("")
        private set
    var options by mutableStateOf(SearchIn())
        private set
    var hits by mutableStateOf<Map<String, ChatMatches>>(emptyMap())
        private set
    var searching by mutableStateOf(false)
        private set
    var problem by mutableStateOf<String?>(null)
        private set

    /** The match the user is at, and the text around it. */
    var selected by mutableStateOf<ULong?>(null)
        private set
    var excerpt by mutableStateOf("")
        private set
    private var job: Job? = null

    val active get() = query.isNotBlank()
    val rows: List<ULong> get() = chat?.let { hits[it]?.rows }.orEmpty()

    /** "3 of 12". */
    val position: String
        get() {
            val at = rows.indexOf(selected)
            return if (at >= 0) "${at + 1} of ${rows.size}" else if (rows.size == 1) "1 match" else "${rows.size} matches"
        }

    fun ask(query: String, options: SearchIn = this.options, first: ULong? = null) {
        if (query == this.query && options == this.options && first == null) return
        this.query = query
        this.options = options
        hits = emptyMap()
        excerpt = ""
        selected = first
        problem = null
        search(wait = first == null)
        if (first != null) jump(first)
    }

    fun step(back: Boolean) {
        val all = rows
        if (all.isEmpty()) return
        val at = all.indexOf(selected)
        val next = if (at < 0) (if (back) all.lastIndex else 0) else (at + (if (back) -1 else 1) + all.size) % all.size
        selected = all[next]
        jump(all[next])
        search(wait = false)
    }

    private fun search(wait: Boolean) {
        job?.cancel()
        searching = active
        if (!active) return
        val request = ChatSearch(query, chat, options.toolOutput, options.thinking, options.attachmentNames, selected)
        job = main.launch {
            try {
                if (wait) delay(PAUSE_MS)
                val found = find(request)
                hits = found.associateBy { it.chatId }
                excerpt = if (selected != null) found.firstOrNull()?.preview.orEmpty() else ""
                problem = null
                // A search over all chats says only where. The text around each first match comes one by one.
                if (chat == null) for (match in found.take(MOST_EXCERPTS)) {
                    val first = match.rows.firstOrNull() ?: continue
                    val text = find(request.copy(chatId = match.chatId, selected = first)).firstOrNull()?.preview.orEmpty()
                    hits = hits + (match.chatId to match.copy(preview = text))
                }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                hits = emptyMap()
                problem = error.words()
            }
            searching = false
        }
    }

    private companion object {
        /** Typing goes on for a moment before it searches. */
        const val PAUSE_MS = 150L
        const val MOST_EXCERPTS = 40
    }
}

/** What a search looks through besides messages and answers. */
data class SearchIn(val toolOutput: Boolean = true, val thinking: Boolean = false, val attachmentNames: Boolean = true)
