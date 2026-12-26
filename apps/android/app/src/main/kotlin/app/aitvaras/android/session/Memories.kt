package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_ffi.MemoryEraseListener
import uniffi.aitvaras_ffi.MemoryScreenSubscription
import uniffi.aitvaras_viewmodels.MemoryActorView
import uniffi.aitvaras_viewmodels.MemoryChangeKind
import uniffi.aitvaras_viewmodels.MemoryChangeRow
import uniffi.aitvaras_viewmodels.MemoryField
import uniffi.aitvaras_viewmodels.MemoryFilter
import uniffi.aitvaras_viewmodels.MemoryKindFilter
import uniffi.aitvaras_viewmodels.MemoryListener
import uniffi.aitvaras_viewmodels.MemoryPageRow
import uniffi.aitvaras_viewmodels.MemoryPatch
import uniffi.aitvaras_viewmodels.MemoryRow
import uniffi.aitvaras_viewmodels.MemoryScopeFilter
import uniffi.aitvaras_viewmodels.MemoryStateFilter

/** The Memory page. Memories are synced, so this is the phone's own copy and works offline. */
class Memories(private val core: AitvarasCore, private val main: CoroutineScope) {
    val list = KeyedList<MemoryPageRow>()

    var filter by mutableStateOf(EVERYTHING)
        private set

    private val subscription: MemoryScreenSubscription = core.subscribeMemories(EVERYTHING, object : MemoryListener {
        override fun onPatches(patches: List<MemoryPatch>) {
            main.launch { list.apply(patches.map { it.edit() }) }
        }
    })

    fun show(filter: MemoryFilter) {
        this.filter = filter
        subscription.setFilter(filter)
    }

    /** The core's question before it erases a memory, answered with [answerErase]. */
    class EraseQuestion(val card: String, val summary: String)

    var erasing by mutableStateOf<EraseQuestion?>(null)
        private set

    /** Asks the core to erase a memory. It puts the question, and does nothing without a yes. */
    fun erase(session: Session, memory: MemoryRow) = session.act {
        try {
            core.eraseMemory(memory.id, object : MemoryEraseListener {
                override fun confirm(cardId: String, summary: String) {
                    main.launch { erasing = EraseQuestion(cardId, summary) }
                }
            })
        } finally {
            erasing = null
        }
    }

    fun answerErase(session: Session, question: EraseQuestion, approve: Boolean) {
        if (erasing !== question) return
        erasing = null
        session.act { if (approve) core.approve(question.card, false) else core.deny(question.card, null) }
    }

    suspend fun close() = subscription.end()

    private companion object {
        val EVERYTHING = MemoryFilter(MemoryScopeFilter.All, MemoryStateFilter.IN_USE, MemoryKindFilter.ALL, "")
    }
}

/** The page's sentences, the same as the Mac's `MemoryWords`. */
object MemoryWords {
    fun source(actor: MemoryActorView) = when (actor) {
        is MemoryActorView.You -> "You added it"
        is MemoryActorView.Agent -> "From " + chat(actor.chatTitle)
        is MemoryActorView.Cleanup -> "Added by Aitvaras"
    }

    fun by(actor: MemoryActorView) = when (actor) {
        is MemoryActorView.You -> "You"
        is MemoryActorView.Agent -> agent(actor.agent) + " in " + chat(actor.chatTitle)
        is MemoryActorView.Cleanup -> "Cleanup"
    }

    /** `null` for a project whose name hasn't synced yet. */
    fun scope(memory: MemoryRow) = if (memory.projectId == null) "Everywhere" else memory.projectName ?: "A project"

    fun change(change: MemoryChangeRow): String {
        val what = when (change.kind) {
            MemoryChangeKind.SAVED -> "Saved"
            MemoryChangeKind.CHANGED -> changed(change.fields)
            MemoryChangeKind.ARCHIVED -> "Archived"
            MemoryChangeKind.TRASHED -> "Moved to trash"
            MemoryChangeKind.RESTORED -> "Restored"
            MemoryChangeKind.UNDONE -> "Undone"
            MemoryChangeKind.OTHER -> "Changed"
        }
        val before = change.textBefore?.takeIf { MemoryField.TEXT in change.fields }
        return "$what: ${change.title?.let { "“$it”" } ?: "Erased"}" + before?.let { " (was “$it”)" }.orEmpty()
    }

    private fun changed(fields: List<MemoryField>) = when (fields.singleOrNull()) {
        MemoryField.SCOPE -> "Moved"
        MemoryField.ALWAYS_KNOWN -> "Always known changed"
        MemoryField.SENSITIVE -> "Local models only changed"
        MemoryField.END_DATE -> "End date changed"
        else -> "Changed"
    }

    private fun agent(id: String) = when (id) {
        "claude" -> "Claude"
        "codex" -> "Codex"
        "pi" -> "Local model"
        else -> id
    }

    private fun chat(title: String?) = title?.let { "“$it”" } ?: "a chat on another device"
}
