package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.SendTiming
import uniffi.aitvaras_viewmodels.TranscriptListener
import uniffi.aitvaras_viewmodels.TranscriptPatch

/**
 * The chat on screen: its transcript, and what the user typed. It comes over
 * the mesh from [device], or without one from the read-only copy this phone
 * keeps. Closing it ends the subscription.
 */
class OpenChat(val id: String, val device: PairedDevice?, private val session: Session, main: CoroutineScope) {
    private var subscription: WindowScreenSubscription? = null

    /** A copy has none: they show with the chat itself. */
    val subchats = Subchats(id, main)
    val transcript = Transcript { subscription?.setWindow(it) }

    /** The match to scroll to. A new object each time, so the same row can be asked for twice. */
    var jump by mutableStateOf<Jump?>(null)
        private set

    class Jump(val seq: ULong)

    val finder = ChatFinder(id, main, { seq ->
        transcript.around(seq)
        transcript.found = seq
        jump = Jump(seq)
    }) { session.core.searchChats(it) }

    /** The search field over the transcript is open. */
    var finds by mutableStateOf(false)
        private set

    fun find(query: String = "", options: SearchIn = SearchIn(), first: ULong? = null) {
        finds = true
        if (query.isNotEmpty()) finder.ask(query, options, first)
    }

    fun endFind() {
        finds = false
        jump = null
        transcript.found = null
        finder.ask("")
    }

    /** What isn't sent yet. The session keeps it, also while the chat is closed. */
    internal val written = session.drafts[DraftPlace.Chat(id)]
    var draft by written::text
    val attachments get() = written.attachments

    /** A message is on its way; the field keeps its text until it arrived. */
    val sending get() = id in session.sending

    /** While a turn runs, the message waits for its end. */
    fun send() = send(written)

    /** Also once the user went elsewhere: what was said is text only then. */
    internal fun send(message: Draft) {
        val core = device?.core ?: return
        val text = message.text.trim()
        val attachments = message.attachments
        val files = attachments.ready.map { it.id }
        if ((text.isEmpty() && files.isEmpty()) || attachments.adding || sending || lacksModel) return
        session.sending[id] = Unit
        session.act {
            try {
                core.sendMessageWith(id, text, files, SendTiming.AFTER_TURN)
                attachments.sent(files.toSet())
                // What was typed meanwhile stays.
                if (message.text.trim() == text) message.text = ""
                transcript.toEnd()
            } finally {
                session.sending.remove(id)
            }
        }
    }

    /** Another model or agent was picked during this turn: the next one has it. */
    var modelWaits by mutableStateOf(false)

    /** What it ran on is gone from its device: it goes on once another is picked. */
    /** Null until the chat's state was seen once. */
    private var worked: Boolean? = null

    /** What the running turn, or the last one seen, began on. */
    private var ranOn: Pair<ChatAgent?, String> = null to ""

    /** What the chat runs on was changed; a turn that runs still ends on the old one. */
    fun modelChanged() {
        if (working) modelWaits = true
        session.contextSizes.changed(id, working)
    }

    /** A turn began or ended. The CLI tells how large the context is as one ends, for the model it began on. */
    fun turnMoved() {
        val live = transcript.live ?: return
        val before = worked
        worked = working
        if (before == working) return
        if (working || before == null) ranOn = summary?.agent to summary?.model.orEmpty()
        if (working) return
        modelWaits = false
        if (before == true) session.contextSizes.turnEnded(id)
        session.contextSizes.note(id, live.context?.windowTokens, ranOn.first, ranOn.second)
    }

    val lacksModel get() = ChatModels.holdsSend(device, summary)

    /** Compact Now. While a turn runs it waits its turn, and the details say so. */
    fun compact() {
        val core = device?.core ?: return
        session.act { core.sendMessage(id, "/compact") }
    }

    /** A turn runs, also while it waits for the user. */
    val working get() = transcript.live?.state.let { it == ChatState.RUNNING || it == ChatState.NEEDS_YOU }

    val summary: ChatSummary? get() = if (device != null) device.chat(id) else session.copy(id)?.chat

    init {
        val listener = object : TranscriptListener {
            override fun onPatches(patches: List<TranscriptPatch>) {
                main.launch { transcript.apply(patches) }
            }
        }
        subscription = if (device != null) device.core.subscribeTranscript(id, Transcript.tail, listener)
        else session.core.subscribeMirrorTranscript(id, Transcript.tail, listener)
        followSubchats()
    }

    /** Called again when the paired devices change: each has its own part of the subchats. */
    fun followSubchats() {
        if (device != null) subchats.follow(session.devices)
    }

    /** The session keeps them: the chat is opened anew when its device goes away and comes back. */
    fun inputs(request: String): CardInputs = session.cardInputs(id, request)

    suspend fun close() {
        subchats.close()
        subscription?.end()
        subscription = null
    }
}
