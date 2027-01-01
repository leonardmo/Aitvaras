package app.aitvaras.android.session

import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.aitvaras.android.device.Microphone
import app.aitvaras.android.device.MicrophoneException
import app.aitvaras.android.device.MicrophoneProblem
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_viewmodels.DictationProblem
import uniffi.aitvaras_viewmodels.DictationRecording
import uniffi.aitvaras_viewmodels.DictationStage
import uniffi.aitvaras_viewmodels.DictationView
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.SpeechModel
import uniffi.aitvaras_viewmodels.SpeechModelState

/** Sends one message, prepared when the user pressed Send: another chat may be open by the time its text is there. */
typealias SendMessage = (Draft) -> Unit

/**
 * Dictation in the composers (composer.md, "Dictation"). The core has the recordings and turns them into text; this
 * listens to the microphone and puts the text where it belongs. Used on the main thread only.
 */
class Dictation(
    private val core: AitvarasCore, private val microphone: Microphone, private val drafts: Drafts, private val main: CoroutineScope,
    /** Sound came in: the user is speaking into this phone. */
    private val speaks: () -> Unit = {}, private val report: (Exception) -> Unit,
) {
    /** The recording that runs. */
    data class Running(
        /** The message it is for, which may move to another project while it is written. */
        val draft: Draft,
        /** When the microphone began to listen, as the time since the phone started; null while Android asks for it or it starts. */
        val since: Long? = null,
        /** Which press began it: another may have come while Android asked. */
        val press: Any = Any(),
        /** Null until the core and the microphone are ready. */
        val id: String? = null,
        /** The last of it is being saved. */
        val ending: Boolean = false,
    )

    /** One quiet line, for the composer it is about. */
    data class Note(val place: DraftPlace, val text: String, val opensSettings: Boolean = false)

    /** What stands in the place of the message field. */
    sealed interface Field {
        data object Text : Field
        data class Recording(val since: Long?) : Field
        data class Transcribing(val id: String) : Field
    }

    data class Failed(val id: String, val problem: DictationProblem, val seconds: ULong)

    var view by mutableStateOf<DictationView?>(null)
        private set
    var running by mutableStateOf<Running?>(null)
        private set

    /** How loud it was, the latest last. */
    var levels by mutableStateOf<List<Float>>(emptyList())
        private set
    var note by mutableStateOf<Note?>(null)
        private set

    /** The composer that asks whether to download the model. */
    var asksToDownload by mutableStateOf<DraftPlace?>(null)

    /** The app is in front. Behind another one Android gives it no sound, which isn't the other app taking the microphone. */
    var inFront = true

    /** The message each recording is for. */
    private val messages = mutableStateMapOf<String, Draft>()
    private val sends = mutableMapOf<String, SendMessage>()

    /** Texts already put into their message. */
    private val placed = mutableSetOf<String>()

    /** Stopped, but the core hasn't said yet what becomes of them. */
    private val stopped = mutableStateListOf<String>()

    /** The last start or end of a recording. Each waits for the one before, so an end never stops the microphone of the next recording. */
    private var turn: Job? = null

    /** The last text on its way into the saved drafts, and the last recording on its way out. */
    private var saving: Job? = null
    private var discarding: Job? = null
    private var hiding: Job? = null
    private var closed = false

    /** The message written at [place], for what was corrected in it. */
    fun message(place: DraftPlace) = drafts[place]

    /** The composer on screen. */
    private var shownPlace: DraftPlace? = null

    init {
        // The message moved, and with it what is being said for it.
        drafts.moved = { from, to ->
            for (id in messages.filterValues { it === from }.keys) messages[id] = to
            running?.let { if (it.draft === from) running = it.copy(draft = to) }
        }
    }

    // What a composer shows.

    /** Without the speech engine in this copy there is no mic. */
    val isThere get() = view?.model != null

    fun field(place: DraftPlace): Field {
        running?.let { if (it.draft.place == place && !it.ending) return Field.Recording(it.since) }
        // Between the stop and the core's word: the message isn't whole yet.
        stopped.firstOrNull { messages[it]?.place == place }?.let { return Field.Transcribing(it) }
        return recordings(place).firstOrNull { it.stage is DictationStage.Transcribing }?.let { Field.Transcribing(it.id) } ?: Field.Text
    }

    /** The oldest recording that isn't text. */
    fun failed(place: DraftPlace): Failed? =
        recordings(place).firstNotNullOfOrNull { one -> (one.stage as? DictationStage.Failed)?.let { Failed(one.id, it.problem, one.seconds) } }

    private fun recordings(place: DraftPlace): List<DictationRecording> = view?.recordings.orEmpty().filter { (messages[it.id]?.place ?: it.place) == place }

    // What the user does.

    /** The mic. [ask] asks for the microphone the first time; later it only says what the user chose. */
    fun press(draft: Draft, ask: suspend () -> Boolean) {
        running?.let {
            if (it.draft === draft) stop()
            return
        }
        if (field(draft.place) != Field.Text) return
        when (view?.model?.state) {
            SpeechModelState.Ready -> start(draft, ask)
            SpeechModelState.Missing -> asksToDownload = draft.place
            is SpeechModelState.Paused -> download()
            is SpeechModelState.Downloading, null -> {}
        }
    }

    private fun start(draft: Draft, ask: suspend () -> Boolean) {
        if (closed) return
        val new = Running(draft)
        running = new
        levels = emptyList()
        note = null
        inTurn { begin(new.press, ask) }
    }

    private suspend fun begin(press: Any, ask: suspend () -> Boolean) {
        // Null once the user left, pressed the ✕ or began again while this waited, Android asked or the core began.
        fun mine() = running?.takeIf { it.press === press }
        if (mine() == null) return
        val allowed = ask()
        val asked = mine() ?: return
        if (!allowed) return gaveUp(MicrophoneProblem.NotAllowed)
        var id: String? = null
        try {
            id = core.beginDictation(asked.draft.place)
            val begun = mine() ?: return core.discardDictation(id)
            messages[id] = begun.draft
            running = begun.copy(id = id)
            listen(id)
        } catch (error: CancellationException) {
            throw error
        } catch (error: MicrophoneException) {
            if (mine() != null) gaveUp(error.problem)
        } catch (error: Exception) {
            report(error)
            if (mine() == null) return
            running = null
            id?.let { kept -> inTurn { run { core.interruptDictation(kept) } } }
        }
    }

    private suspend fun listen(id: String) {
        microphone.start({ sound, loud ->
            // On the microphone's thread, one after the other, and before `stop` returns.
            try {
                val goesOn = core.appendDictation(id, sound)
                main.launch {
                    heard(loud, id)
                    if (!goesOn && running?.id == id) stop()
                }
            } catch (error: Exception) {
                main.launch { broke(id, error) }
            }
        }) { problem -> main.launch { if (running?.id == id) gaveUp(problem) } }
        // Ended while the microphone started.
        val now = running?.takeIf { it.id == id } ?: return microphone.stop()
        running = now.copy(since = SystemClock.elapsedRealtime())
    }

    /** Runs [work] once every start and end before it is through. */
    private fun inTurn(work: suspend () -> Unit) {
        val before = turn
        // Known before it runs: what it starts itself comes after it.
        val next = main.launch(start = CoroutineStart.LAZY) {
            before?.join()
            work()
        }
        turn = next
        next.start()
    }

    private fun heard(more: List<Float>, id: String) {
        if (running?.id != id) return
        speaks()
        levels = (levels + more).takeLast(MOST_LEVELS)
    }

    /** Ends the recording. Its text goes into the message, and with [send] the message goes out. */
    fun stop(send: SendMessage? = null) {
        val ending = running ?: return
        if (ending.ending) return
        // Nothing was recorded yet: Send sends what is written.
        val id = ending.id
        if (id == null) {
            running = null
            if (send != null && ending.draft.waits) send(ending.draft)
            return
        }
        running = ending.copy(ending = true)
        if (send != null) sends[id] = send
        stopped += id
        inTurn {
            microphone.stop()
            // Unless the user pressed the ✕ meanwhile.
            if (id in messages) try {
                core.finishDictation(id, send != null)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                stopped -= id
                report(error)
            }
            if (running?.id == id) running = null
        }
    }

    /** The ✕, while it records or becomes text. */
    fun discard(place: DraftPlace) {
        when (val field = field(place)) {
            Field.Text -> {}
            is Field.Transcribing -> discard(field.id)
            is Field.Recording -> {
                val id = running?.id
                running = null
                if (id == null) return
                forget(id)
                inTurn {
                    microphone.stop()
                    run { core.discardDictation(id) }
                }
            }
        }
    }

    fun discard(id: String) {
        forget(id)
        // Its last sound is still being saved.
        if (running?.id == id) return inTurn { run { core.discardDictation(id) } }
        val before = discarding
        discarding = main.launch {
            before?.join()
            run { core.discardDictation(id) }
        }
    }

    fun retry(id: String) = act { core.retryDictation(id) }

    fun download() = act { core.downloadSpeechModel() }

    fun pauseDownload() = act { core.pauseSpeechModel() }

    fun removeModel() = act { core.removeSpeechModel() }

    /** The composer on screen now. Nobody is recorded where they don't see it. */
    fun shows(place: DraftPlace?) {
        shownPlace = place
        if (running?.let { it.draft.place != place } == true) stop()
    }

    /** The app closes: what was said stays with the core. A text that comes now stays there too, and its recording can be tried again. */
    suspend fun close() {
        closed = true
        if (running != null) {
            running = null
            microphone.stop()
        }
        // What the user discarded goes. Not while Android still asks for the microphone: that can take as long as it wants.
        withTimeoutOrNull(CLOSES_MS) { turn?.join() }
        saving?.join()
        discarding?.join()
    }

    // What comes back.

    fun apply(new: DictationView) {
        val had = view?.model?.state
        view = new
        if (new.model?.state == SpeechModelState.Ready && had != null && had != SpeechModelState.Ready) shownPlace?.let { show(Note(it, "You can dictate now.")) }
        placed.retainAll(new.recordings.map { it.id }.toSet())
        for (one in new.recordings) if (one.stage != DictationStage.Recording) stopped -= one.id
        if (closed) return
        for (one in new.recordings) {
            val stage = one.stage as? DictationStage.Text ?: continue
            if (!placed.add(one.id)) continue
            val draft = messages.getOrPut(one.id) { drafts[one.place] }
            val send = sends[one.id].takeIf { stage.send }
            if (stage.text.isEmpty()) {
                show(Note(draft.place, "Nothing was said."))
                discard(one.id)
                continue
            }
            draft.insert(stage.text, stage.changes)
            keep(one.id)
            send?.invoke(draft)
        }
    }

    /** The sound goes once its text can't be lost any more. */
    private fun keep(id: String) {
        val before = saving
        // The first save takes what the message has now.
        drafts.flush()
        saving = main.launch {
            before?.join()
            while (true) {
                val draft = messages[id] ?: return@launch
                if (!drafts.save(draft)) return@launch
                // It moved meanwhile, and where it is now may not be saved yet.
                if (messages[id] === draft) break
            }
            discard(id)
        }
    }

    private fun show(note: Note) {
        this.note = note
        hiding?.cancel()
        // One with a button waits for the next recording.
        if (note.opensSettings) return
        hiding = main.launch {
            delay(NOTE_STAYS_MS)
            hideNote()
        }
    }

    private fun hideNote() {
        note = null
    }

    private fun gaveUp(problem: MicrophoneProblem) {
        val ended = running ?: return
        if (ended.ending) return
        // The user left the app, which is like pressing the mic.
        if (problem == MicrophoneProblem.Taken && !inFront) return stop()
        running = null
        // A recording that was cut off says so itself.
        DictationWords.of(problem)?.let { show(Note(ended.draft.place, it, problem == MicrophoneProblem.NotAllowed)) }
        val id = ended.id ?: return
        inTurn {
            microphone.stop()
            run { core.interruptDictation(id) }
        }
    }

    /** The sound can't be saved. What there is stays. */
    private fun broke(id: String, error: Exception) {
        val broken = running ?: return
        if (broken.id != id || broken.ending) return
        running = null
        report(error)
        inTurn {
            microphone.stop()
            run { core.interruptDictation(id) }
        }
    }

    private fun forget(id: String) {
        messages -= id
        sends -= id
        stopped -= id
    }

    private fun act(work: suspend () -> Unit) {
        main.launch { run(work) }
    }

    private suspend fun run(work: suspend () -> Unit) {
        try {
            work()
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            report(error)
        }
    }

    companion object {
        const val NOTE_STAYS_MS = 4_000L
        private const val CLOSES_MS = 2_000L
        private const val MOST_LEVELS = 400
    }
}

/** What dictation says, the same on every device (composer.md). */
object DictationWords {
    const val QUESTION = "Download the speech model?"

    fun explanation(model: SpeechModel) =
        "Dictation needs a speech model of ${size(model.size)} on this device. It is downloaded once. The recording never leaves this device.\n\n" +
            "${model.name} by NVIDIA, licensed under CC BY 4.0, converted by ggml-org."

    /** The model's line in Settings. */
    fun hint(model: SpeechModel) = download(model) ?: "${size(model.size)}, by NVIDIA (CC BY 4.0). Speech becomes text on this device only."

    fun size(bytes: ULong) = "${megabytes(bytes)} MB"

    private fun megabytes(bytes: ULong) = (bytes + 500_000uL) / 1_000_000uL

    /** While it is on its way; null before and after. */
    fun download(model: SpeechModel): String? = when (val state = model.state) {
        SpeechModelState.Ready, SpeechModelState.Missing -> null
        is SpeechModelState.Downloading -> "Speech model: ${megabytes(state.done)} of ${size(model.size)}"
        is SpeechModelState.Paused -> "Speech model: ${megabytes(state.done)} of ${size(model.size)}. ${state.why ?: "Paused."}"
    }

    fun failure(problem: DictationProblem, seconds: ULong): String {
        val what = when (problem) {
            DictationProblem.INTERRUPTED -> "The recording was interrupted"
            DictationProblem.CLOSED -> "Aitvaras closed before this recording was text"
            DictationProblem.FAILED, DictationProblem.SLOW -> "This recording couldn't be turned into text"
            DictationProblem.NO_MODEL -> "The speech model is missing or damaged"
        }
        return "$what (${clock(seconds.toLong() * 1000)})."
    }

    fun of(problem: MicrophoneProblem): String? = when (problem) {
        MicrophoneProblem.NotAllowed -> "Aitvaras isn't allowed to use the microphone."
        MicrophoneProblem.Missing -> "No microphone found."
        MicrophoneProblem.Silent -> "The microphone delivers no sound."
        MicrophoneProblem.Busy -> "Another app is using the microphone."
        MicrophoneProblem.Taken -> null
    }
}
