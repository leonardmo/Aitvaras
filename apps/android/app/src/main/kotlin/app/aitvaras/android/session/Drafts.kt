package app.aitvaras.android.session

import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.text.TextRange
import app.aitvaras.android.device.SharedFiles
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.DictatedTerm
import uniffi.aitvaras_viewmodels.DraftChoice
import uniffi.aitvaras_viewmodels.DraftDevice
import uniffi.aitvaras_viewmodels.DraftPick
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.ProjectRow

/** The message being written in one chat, or for a new chat of one project (chat.md, "Drafts"). */
class Draft(val place: DraftPlace, val attachments: Attachments) {
    private var written by mutableStateOf("")
    var text: String
        get() = written
        set(value) {
            if (value != written) {
                corrected = corrected.following(written, value)
                written = value
            }
            chat?.holdLocal()
        }

    /** The dictated words in it that were written as terms of the chat. */
    var corrected by mutableStateOf(emptyList<CorrectedTerm>())
        private set

    init {
        attachments.changed = { chat?.holdLocal() }
    }

    /** The new chat it is written for, with everything chosen there. */
    var chat by mutableStateOf<NewChat?>(null)

    /** Its message starts a chat now: nothing moves in or out until it did. */
    var starting = false

    /** What was chosen for it before the app ended, until its device is known. */
    private var keptPick by mutableStateOf<SavedPick?>(null)
    var pick: SavedPick?
        get() = chat?.takeIf { it.device != null }?.saved ?: keptPick
        set(value) {
            keptPick = value
        }

    /** Something here isn't sent yet. */
    val waits get() = text.isNotBlank() || attachments.ready.isNotEmpty()

    /** What is selected in the field; null before it was used. */
    var selected by mutableStateOf<TextRange?>(null)

    /** The corrected word the cursor stands in. */
    val pointed get() = selected?.takeIf { it.collapsed }?.let { at -> corrected.firstOrNull { at.start in it.start until it.end } }

    /** Puts back what was heard. */
    fun undo(term: CorrectedTerm) {
        if (term !in corrected) return
        val end = term.start + term.heard.length
        caret = end
        selected = TextRange(end)
        val now = text.replaceRange(term.start, term.end, term.heard)
        val left = corrected.replacing(term.start, term.end, term.heard.length, now)
        text = now
        corrected = left
    }

    /** Where the cursor goes once the field shows what was put in. */
    private var caret: Int? = null

    /** Puts dictated text at the cursor, or over what is selected, with a space where two words would touch. */
    fun insert(dictated: String, changes: List<DictatedTerm> = emptyList()) {
        val place = selected?.takeIf { it.max <= text.length } ?: TextRange(text.length)
        val left = text.substring(0, place.min)
        val right = text.substring(place.max)
        val before = if (left.isEmpty() || left.last().isWhitespace() || left.last() in OPENS) "" else " "
        val after = if (right.firstOrNull()?.isLetterOrDigit() == true) " " else ""
        val end = left.length + before.length + dictated.length + after.length
        caret = end
        selected = TextRange(end)
        val whole = left + before + dictated + after + right
        val kept = corrected.replacing(place.min, place.max, end - left.length, whole)
        text = whole
        val start = left.length + before.length
        corrected = kept + changes.map { CorrectedTerm(start + it.start.toInt(), start + (it.start + it.length).toInt(), it.heard) }
    }

    /** Takes over what now stands in front of this text, from the message it was in. */
    internal fun takeCorrected(from: Draft) {
        corrected = from.corrected + corrected
    }

    /** Where the field puts the cursor when its text was changed from outside; null is the end. */
    fun takeCaret(): Int? = caret.also { caret = null }

    /** Puts [before] in front of what is written, so neither is lost. */
    fun prepend(before: String) {
        text = Session.putBack(before, text)
    }

    /** As the core keeps it. */
    internal val kept get() = if (waits) Kept(text, attachments.ready.map { it.id }, pick?.forCore()) else Kept.nothing

    internal data class Kept(val text: String, val files: List<String>, val pick: DraftPick?) {
        companion object {
            val nothing = Kept("", emptyList(), null)
        }
    }

    private companion object {
        /** No space after these. */
        const val OPENS = "([{\"„“‚‘"
    }
}

/** Every draft on this phone. The core keeps them; they are saved shortly after each change, on leaving a chat and the app. */
class Drafts(private val core: AitvarasCore, private val files: SharedFiles, private val main: CoroutineScope, private val report: (Exception) -> Unit) {
    private val all = mutableStateMapOf<DraftPlace, Draft>()

    /** What the core has. A draft whose save failed is there with null, so the next save tries again. */
    private val saved = mutableMapOf<DraftPlace, Draft.Kept?>()

    /** One read or write after the other, so an older text never lands on a newer one. */
    private val order = Mutex()
    private var watching: Job? = null

    /** The last write, and whose last one failed. */
    private var last: Job? = null
    private val failed = mutableSetOf<DraftPlace>()

    /** What was written in one goes on in the other. */
    var moved: (from: Draft, to: Draft) -> Unit = { _, _ -> }
    private var failing = false

    /** The chats with something unsent, for the pencil in the lists. */
    val chats: Set<String> by derivedStateOf { all.values.filter { it.waits }.mapNotNull { (it.place as? DraftPlace.Chat)?.id }.toSet() }

    operator fun get(place: DraftPlace): Draft = all.getOrPut(place) {
        val stage = object : FileStage {
            override suspend fun stage(path: String) = core.stageAttachment(path)
            override suspend fun discard(id: String) = core.discardAttachment(id)
        }
        Draft(place, Attachments(stage, files, main))
    }

    fun waits(place: DraftPlace) = all[place]?.waits == true

    /** What is still in [from] goes on in [to], with files that are still being added. */
    fun move(from: Draft, to: Draft) {
        if (from === to) return
        to.prepend(from.text)
        to.takeCorrected(from)
        to.attachments.takeFrom(from.attachments)
        from.text = ""
        moved(from, to)
    }

    /** Reads what was unsent when the app ended, and from then on saves what changes. */
    suspend fun begin() {
        load()
        watching = main.launch {
            snapshotFlow { all.values.map { it.kept } }.collect {
                delay(SAVE_AFTER_MS)
                flush()
            }
        }
    }

    internal suspend fun load() {
        try {
            for (stored in core.drafts()) this[stored.place].apply {
                prepend(stored.text)
                attachments.restore(stored.attachments)
                pick = stored.pick?.let { SavedPick.of(place, it) }
                saved[place] = kept
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            report(error)
        }
    }

    /** Saves what changed now. */
    fun flush() {
        val changed = all.values.map { it.place to it.kept }.filter { (place, kept) -> if (place in saved) saved[place] != kept else kept != Draft.Kept.nothing }
        if (changed.isEmpty()) return
        saved += changed
        last = main.launch { order.withLock { for ((place, kept) in changed) save(place, kept) } }
    }

    /** Saves what [draft] has now. False if that failed; it is tried again later. What changes meanwhile is saved after it, as always. */
    suspend fun save(draft: Draft): Boolean {
        flush()
        last?.join()
        return draft.place !in failed
    }

    private suspend fun save(place: DraftPlace, kept: Draft.Kept) {
        try {
            core.saveDraft(place, kept.text, kept.files, kept.pick)
            failed -= place
            failing = false
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            failed += place
            if (saved[place] === kept) saved[place] = null
            // Once, not with every key.
            if (!failing) report(error)
            failing = true
        }
    }

    /** Returns once everything is saved. */
    suspend fun close() {
        watching?.cancel()
        flush()
        order.withLock {}
    }

    private companion object {
        const val SAVE_AFTER_MS = 500L
    }
}

/** Where the first message for a new chat of this project is written. */
val ProjectRow.newChatPlace get() = DraftPlace.NewChat(id.takeUnless { isGeneral })

/** What a new chat's text was written for. */
data class SavedPick(
    /** None is General. */
    val projectId: String?, val device: String?, val touched: Boolean,
    val agent: String, val account: String?, val model: String, val effort: String, val localOn: String?,
    /** Full access isn't kept: the user chooses it again. */
    val mode: String?,
) {
    val place get() = DraftPlace.NewChat(projectId)

    fun values() = arrayOf(projectId, device, touched.toString(), agent, account, model, effort, localOn, mode)

    private fun mode() = ChatMode.entries.firstOrNull { it.name == mode && it != ChatMode.FULL_ACCESS }

    fun forCore(): DraftPick {
        val made = (localOn ?: device)?.let(DraftDevice::Paired) ?: DraftDevice.ThisDevice
        val agent = ChatAgent.entries.firstOrNull { it.name == agent }
        return DraftPick(device?.let(DraftDevice::Paired), if (touched && agent != null) DraftChoice(agent, account, model, effort, made) else null, mode())
    }

    companion object {
        fun of(values: Array<String?>?): SavedPick? {
            if (values?.size != 9) return null
            return SavedPick(values[0], values[1], values[2] == "true", values[3].orEmpty(), values[4], values[5].orEmpty(), values[6].orEmpty(), values[7], values[8])
        }

        fun of(place: DraftPlace, pick: DraftPick): SavedPick? {
            if (place is DraftPlace.Chat) return null
            // A subchat's project is its parent's.
            val project = (place as? DraftPlace.NewChat)?.project
            val choice = pick.choice
            val localOn = (choice?.madeFor as? DraftDevice.Paired)?.id?.takeIf { choice.agent == ChatAgent.PI && choice.model.isNotEmpty() }
            return SavedPick(
                project, (pick.device as? DraftDevice.Paired)?.id, choice != null, choice?.agent?.name.orEmpty(), choice?.account, choice?.model.orEmpty(), choice?.effort.orEmpty(),
                localOn, pick.mode?.takeIf { it != ChatMode.FULL_ACCESS }?.name,
            )
        }
    }
}
