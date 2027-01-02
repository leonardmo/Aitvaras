package app.aitvaras.android

import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.text.TextRange
import app.aitvaras.android.device.MicrophoneProblem
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Dictation
import app.aitvaras.android.session.DictationWords
import app.aitvaras.android.session.Draft
import app.aitvaras.android.session.Drafts
import app.aitvaras.android.session.WordList
import app.aitvaras.android.ui.chat.shownLevels
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.DictatedTerm
import uniffi.aitvaras_viewmodels.DictationProblem
import uniffi.aitvaras_viewmodels.DictationRecording
import uniffi.aitvaras_viewmodels.DictationStage
import uniffi.aitvaras_viewmodels.DictationView
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.SpeechModel
import uniffi.aitvaras_viewmodels.SpeechModelState

/** Dictation in the composers (composer.md, "Dictation"), with stand-ins for the microphone and the engine. As the Mac's `DictationTests`. */
@RunWith(RobolectricTestRunner::class)
class DictationTest {
    private val core = SilentCore()
    private val microphone = FakeMicrophone()
    private val main = CoroutineScope(Dispatchers.Main)
    private val errors = mutableListOf<Exception>()
    private val chat = DraftPlace.Chat("c")
    private val other = DraftPlace.Chat("other")
    private val drafts = Drafts(core, SharedFiles(RuntimeEnvironment.getApplication()), main) { errors += it }
    private var spoke = 0
    private val dictation = Dictation(core, microphone, drafts, main, { spoke++ }) { errors += it }
    private var asked = 0
    private var allowed: CompletableDeferred<Boolean> = CompletableDeferred(true)
    private val sent = mutableListOf<String>()

    /** As a chat sends: the message is gone once it is out. */
    private val send: (Draft) -> Unit = {
        sent += it.text
        it.text = ""
    }

    @Before
    fun begin() {
        show(SpeechModelState.Ready)
        dictation.shows(chat)
    }

    @After
    fun end() = main.cancel()

    private fun run(ms: Long = 0) {
        Snapshot.sendApplyNotifications()
        shadowOf(RuntimeEnvironment.getApplication().mainLooper).idleFor(ms, TimeUnit.MILLISECONDS)
    }

    private fun show(state: SpeechModelState, vararg recordings: DictationRecording) = dictation.apply(DictationView(SpeechModel("M", 669_000_000uL, state), recordings.toList()))

    private fun shows(stage: DictationStage, place: DraftPlace = chat) {
        show(SpeechModelState.Ready, DictationRecording("r1", place, 42uL, stage))
        run()
    }

    private fun press(draft: Draft = drafts[chat]) {
        dictation.press(draft) {
            asked++
            allowed.await()
        }
        run()
    }

    private fun stop(with: ((Draft) -> Unit)? = null) {
        dictation.stop(with)
        run()
    }

    private fun discard(place: DraftPlace = chat) {
        dictation.discard(place)
        run()
    }

    private fun close() {
        val closing = main.launch { dictation.close() }
        run(3_000)
        assertTrue(closing.isCompleted)
    }

    private fun records(place: DraftPlace = chat) = dictation.field(place) is Dictation.Field.Recording

    // Both endings.

    @Test
    fun theMicPutsTheTextAtTheCursor() {
        val draft = drafts[chat]
        draft.text = "Fix the, please"
        draft.selected = TextRange(7)
        press()
        assertTrue(records())
        microphone.say(2, 0.5f)
        run()
        assertEquals(listOf(0.5f), dictation.levels)
        assertEquals("the user is at this phone", 1, spoke)
        press()
        assertEquals(listOf("begin", "append 2", "finish r1 false"), core.dictated)
        assertFalse(microphone.listens)
        shows(DictationStage.Transcribing(false))
        assertEquals(Dictation.Field.Transcribing("r1"), dictation.field(chat))
        shows(DictationStage.Text("flaky test", emptyList(), false))
        assertEquals("Fix the flaky test, please", draft.text)
        assertEquals(18, draft.takeCaret())
        assertEquals("discard r1", core.dictated.last())
        // The same view again adds nothing.
        shows(DictationStage.Text("flaky test", emptyList(), false))
        assertEquals("Fix the flaky test, please", draft.text)
        assertEquals(emptyList<Exception>(), errors)
    }

    @Test
    fun sendGoesToTheChatItWasPressedInWhileAnotherIsOpen() {
        val draft = drafts[chat]
        draft.text = "Please:"
        press()
        stop { send(it) }
        dictation.shows(other)
        shows(DictationStage.Transcribing(true))
        assertEquals("nothing goes without what was said", emptyList<String>(), sent)
        shows(DictationStage.Text("run the tests", emptyList(), true))
        assertEquals(listOf("Please: run the tests"), sent)
        assertEquals("", draft.text)
        assertEquals("", drafts[other].text)
    }

    @Test
    fun nothingSaidSendsNothing() {
        drafts[chat].text = "Typed"
        press()
        stop { send(it) }
        shows(DictationStage.Text("", emptyList(), true))
        assertEquals(emptyList<String>(), sent)
        assertEquals("Typed", drafts[chat].text)
        assertEquals("Nothing was said.", dictation.note?.text)
        assertEquals("discard r1", core.dictated.last())
        run(4_000)
        assertNull(dictation.note)
    }

    @Test
    fun discardingLeavesTheMessage() {
        drafts[chat].text = "Typed"
        press()
        discard()
        assertEquals(Dictation.Field.Text, dictation.field(chat))
        assertEquals("discard r1", core.dictated.last())
        assertFalse(microphone.listens)
        assertEquals("Typed", drafts[chat].text)
    }

    /** The text of a new chat's recording follows the message into the chat. */
    @Test
    fun theTextFollowsAMovedMessage() {
        val place = DraftPlace.NewChat(null)
        dictation.shows(place)
        press(drafts[place])
        stop()
        drafts.move(drafts[place], drafts[chat])
        shows(DictationStage.Transcribing(false), place)
        assertEquals(Dictation.Field.Transcribing("r1"), dictation.field(chat))
        assertEquals(Dictation.Field.Text, dictation.field(place))
        shows(DictationStage.Text("Hello", emptyList(), false), place)
        assertEquals("Hello", drafts[chat].text)
    }

    /** Another project chosen for the new chat while the user speaks. */
    @Test
    fun aRecordingGoesOnWhileItsMessageMoves() {
        val from = DraftPlace.NewChat(null)
        val to = DraftPlace.NewChat("garden")
        dictation.shows(from)
        press(drafts[from])
        drafts.move(drafts[from], drafts[to])
        dictation.shows(to)
        run()
        assertTrue(records(to))
        assertTrue(microphone.listens)
        press(drafts[to])
        shows(DictationStage.Text("Water", emptyList(), false), from)
        assertEquals("Water", drafts[to].text)
    }

    // Nothing said is lost.

    @Test
    fun theSoundGoesOnlyOnceItsTextIsSaved() {
        press()
        stop()
        val wait = CompletableDeferred<Unit>()
        core.draftsWait = wait
        shows(DictationStage.Text("said", emptyList(), false))
        assertEquals("said", drafts[chat].text)
        assertFalse("discard r1" in core.dictated)
        // The user goes on writing meanwhile.
        drafts[chat].text += " and typed"
        wait.complete(Unit)
        run()
        assertEquals("said", core.drafts[chat]?.text)
        assertTrue("discard r1" in core.dictated)
        drafts.flush()
        run()
        assertEquals("said and typed", core.drafts[chat]?.text)
    }

    @Test
    fun theSoundStaysWhenItsTextCannotBeSaved() {
        core.draftsProblem = CoreException.Storage("The disk is full.")
        shows(DictationStage.Text("said", emptyList(), false))
        assertEquals("said", drafts[chat].text)
        close()
        assertFalse("discard r1" in core.dictated)
    }

    /** The new chat took the message while it was being saved. */
    @Test
    fun theSoundStaysWhenTheMovedMessageCannotBeSaved() {
        val place = DraftPlace.NewChat(null)
        val wait = CompletableDeferred<Unit>()
        core.draftsWait = wait
        shows(DictationStage.Text("said", emptyList(), false), place)
        drafts.move(drafts[place], drafts[chat])
        core.draftsProblem = CoreException.Storage("The disk is full.")
        wait.complete(Unit)
        run()
        assertEquals("said", drafts[chat].text)
        assertFalse("discard r1" in core.dictated)
    }

    @Test
    fun theSoundGoesOnceTheMovedMessageIsSaved() {
        val place = DraftPlace.NewChat(null)
        val wait = CompletableDeferred<Unit>()
        core.draftsWait = wait
        shows(DictationStage.Text("said", emptyList(), false), place)
        drafts.move(drafts[place], drafts[chat])
        wait.complete(Unit)
        run()
        assertEquals("said", core.drafts[chat]?.text)
        assertTrue("discard r1" in core.dictated)
    }

    @Test
    fun closingLeavesTheRecordingWithTheCore() {
        press()
        microphone.say()
        close()
        assertFalse(microphone.listens)
        assertEquals(listOf("begin", "append 2"), core.dictated)
    }

    /** The recording the user threw away doesn't come back. */
    @Test
    fun closingWaitsForWhatWasDiscarded() {
        press()
        val wait = CompletableDeferred<Unit>()
        microphone.stopWait = wait
        discard()
        val closing = main.launch { dictation.close() }
        run()
        assertFalse(closing.isCompleted)
        wait.complete(Unit)
        run()
        assertTrue(closing.isCompleted)
        assertEquals(listOf("begin", "discard r1"), core.dictated)
    }

    @Test
    fun closingWaitsForADiscardedTranscription() {
        val wait = CompletableDeferred<Unit>()
        core.discardWait = wait
        shows(DictationStage.Transcribing(false))
        discard()
        val closing = main.launch { dictation.close() }
        run()
        assertFalse(closing.isCompleted)
        wait.complete(Unit)
        run()
        assertTrue(closing.isCompleted)
    }

    @Test
    fun aTextThatComesWhileTheAppClosesKeepsItsSound() {
        press()
        stop()
        close()
        shows(DictationStage.Text("said", emptyList(), false))
        assertEquals("", drafts[chat].text)
        assertFalse("discard r1" in core.dictated)
        press()
        assertNull(dictation.running)
    }

    // One after the other.

    @Test
    fun sendBeforeItListensSendsWhatIsWritten() {
        drafts[chat].text = "Typed"
        allowed = CompletableDeferred()
        press()
        assertEquals(1, asked)
        stop { send(it) }
        assertEquals(listOf("Typed"), sent)
        allowed.complete(true)
        run()
        assertNull(dictation.running)
        assertEquals(emptyList<String>(), core.dictated)
    }

    @Test
    fun sendBeforeItListensSendsNoEmptyMessage() {
        allowed = CompletableDeferred()
        press()
        stop { send(it) }
        assertEquals(emptyList<String>(), sent)
    }

    /** The clock stands while Android asks: nothing is recorded yet. */
    @Test
    fun theClockStartsWhenItListens() {
        allowed = CompletableDeferred()
        press()
        run(700)
        assertEquals(Dictation.Field.Recording(null), dictation.field(chat))
        allowed.complete(true)
        run()
        assertNotNull((dictation.field(chat) as Dictation.Field.Recording).since)
    }

    /** The mic, ✕ and the mic of another chat while Android asks for the microphone. */
    @Test
    fun pressesWhileAndroidAsksMakeOneRecording() {
        val asks = CompletableDeferred<Boolean>()
        allowed = asks
        press()
        discard()
        assertNull(dictation.running)
        dictation.shows(other)
        allowed = CompletableDeferred(true)
        press(drafts[other])
        assertTrue(records(other))
        assertEquals("it waits for the first answer", emptyList<String>(), core.dictated)
        asks.complete(true)
        run()
        assertEquals(listOf("begin"), core.dictated)
        press(drafts[other])
        shows(DictationStage.Text("hello", emptyList(), false), other)
        assertEquals("hello", drafts[other].text)
        assertEquals("", drafts[chat].text)
        assertEquals(emptyList<Exception>(), errors)
    }

    /** The end of a discarded recording never stops the next one. */
    @Test
    fun theNextRecordingWaitsForTheEndOfTheLast() {
        press()
        val wait = CompletableDeferred<Unit>()
        microphone.stopWait = wait
        discard()
        press()
        assertEquals(listOf("begin"), core.dictated)
        wait.complete(Unit)
        run()
        assertEquals(listOf("begin", "discard r1", "begin"), core.dictated)
        assertTrue(records())
        assertTrue(microphone.listens)
    }

    /** The ✕ while the core begins: its recording goes, and the microphone never starts. */
    @Test
    fun discardingWhileTheCoreBegins() {
        val wait = CompletableDeferred<Unit>()
        core.beginWait = wait
        press()
        discard()
        wait.complete(Unit)
        run()
        assertEquals(listOf("begin", "discard r1"), core.dictated)
        assertEquals(0, microphone.starts)
    }

    /** Send right after the end would send the message without what was said. */
    @Test
    fun nothingCanBeSentBetweenTheEndAndTheText() {
        press()
        shows(DictationStage.Recording)
        stop()
        assertNull(dictation.running)
        assertEquals("the core hasn't said it yet", Dictation.Field.Transcribing("r1"), dictation.field(chat))
        shows(DictationStage.Failed(DictationProblem.FAILED))
        assertEquals(Dictation.Field.Text, dictation.field(chat))
    }

    @Test
    fun discardingRightAfterTheEnd() {
        press()
        val wait = CompletableDeferred<Unit>()
        microphone.stopWait = wait
        stop()
        discard()
        wait.complete(Unit)
        run()
        assertEquals(listOf("begin", "discard r1"), core.dictated)
        assertEquals(Dictation.Field.Text, dictation.field(chat))
        assertNull(dictation.running)
        assertEquals(emptyList<Exception>(), errors)
    }

    // What goes wrong.

    @Test
    fun leavingTheChatEndsTheRecording() {
        press()
        dictation.shows(null)
        run()
        assertEquals("finish r1 false", core.dictated.last())
        assertFalse(microphone.listens)
    }

    @Test
    fun aRefusedMicrophoneRecordsNothing() {
        allowed = CompletableDeferred(false)
        press()
        assertEquals("Aitvaras isn't allowed to use the microphone.", dictation.note?.text)
        assertTrue(dictation.note!!.opensSettings)
        assertEquals(Dictation.Field.Text, dictation.field(chat))
        assertEquals(emptyList<String>(), core.dictated)
        run(10_000)
        assertNotNull("its button stays", dictation.note)
    }

    @Test
    fun aMicrophoneThatCannotStartSaysSo() {
        for ((problem, words) in listOf(
            MicrophoneProblem.Missing to "No microphone found.", MicrophoneProblem.Busy to "Another app is using the microphone.",
            MicrophoneProblem.NotAllowed to "Aitvaras isn't allowed to use the microphone.",
        )) {
            core.dictated.clear()
            microphone.problem = problem
            press()
            assertEquals(words, dictation.note?.text)
            assertEquals(listOf("begin", "interrupt r1"), core.dictated)
            assertNull(dictation.running)
        }
        assertEquals(emptyList<Exception>(), errors)
    }

    /** Nothing was heard, and the core keeps nothing of it. */
    @Test
    fun aMicrophoneWithoutSoundSaysSo() {
        press()
        microphone.end(MicrophoneProblem.Silent)
        run()
        assertEquals("The microphone delivers no sound.", dictation.note?.text)
        assertEquals(listOf("begin", "interrupt r1"), core.dictated)
        assertFalse(microphone.listens)
    }

    /** A call or another app took it: what was said stays, and its line says why. */
    @Test
    fun aMicrophoneThatIsTakenKeepsTheRecording() {
        press()
        microphone.say()
        microphone.end(MicrophoneProblem.Taken)
        run()
        assertEquals(listOf("begin", "append 2", "interrupt r1"), core.dictated)
        assertNull(dictation.note)
        shows(DictationStage.Failed(DictationProblem.INTERRUPTED))
        val failed = dictation.failed(chat)!!
        assertEquals("The recording was interrupted (0:42).", DictationWords.failure(failed.problem, failed.seconds))
        assertNull(dictation.failed(other))
        dictation.retry("r1")
        run()
        assertEquals("retry r1", core.dictated.last())
    }

    /** The call's own screen covers the app: that is leaving it, and what was said becomes text. */
    @Test
    fun aCallOverTheAppEndsTheRecordingLikeTheMic() {
        press()
        microphone.say()
        dictation.inFront = false
        microphone.end(MicrophoneProblem.Taken)
        run()
        stop()
        assertEquals(listOf("begin", "append 2", "finish r1 false"), core.dictated)
    }

    /** A retry never sends. */
    @Test
    fun aTriedAgainRecordingGoesIntoTheMessage() {
        press()
        stop { send(it) }
        shows(DictationStage.Failed(DictationProblem.FAILED))
        shows(DictationStage.Text("said", emptyList(), false))
        assertEquals("said", drafts[chat].text)
        assertEquals(emptyList<String>(), sent)
    }

    @Test
    fun aFullDiskEndsItAndKeepsWhatThereIs() {
        core.appendProblem = CoreException.Storage("The disk is full.")
        press()
        microphone.say()
        run()
        assertEquals("interrupt r1", core.dictated.last())
        assertEquals(1, errors.size)
        assertFalse(microphone.listens)
    }

    @Test
    fun theLongestRecordingEndsByItself() {
        core.goesOn = false
        press()
        microphone.say()
        run()
        assertEquals("finish r1 false", core.dictated.last())
    }

    // The model.

    @Test
    fun theFirstPressAsksBeforeItDownloads() {
        show(SpeechModelState.Missing)
        press()
        assertEquals(chat, dictation.asksToDownload)
        assertEquals(emptyList<String>(), core.dictated)
        show(SpeechModelState.Downloading(1uL))
        press()
        assertEquals(emptyList<String>(), core.dictated)
        show(SpeechModelState.Paused(1uL, "No internet."))
        press()
        assertEquals(listOf("download"), core.dictated)
        show(SpeechModelState.Ready)
        assertEquals("You can dictate now.", dictation.note?.text)
        assertEquals("nobody was asked for the microphone yet", 0, asked)
    }

    @Test
    fun aCopyWithoutTheEngineHasNoMic() {
        dictation.apply(DictationView(null, emptyList()))
        assertFalse(dictation.isThere)
        press()
        assertNull(dictation.asksToDownload)
        assertNull(dictation.running)
    }

    @Test
    fun theWords() {
        fun model(state: SpeechModelState) = SpeechModel("M", 668_757_119uL, state)
        assertEquals("Speech model: 210 of 669 MB", DictationWords.download(model(SpeechModelState.Downloading(210_000_000uL))))
        assertEquals("Speech model: 210 of 669 MB. Paused.", DictationWords.download(model(SpeechModelState.Paused(210_000_000uL, null))))
        assertEquals("Speech model: 0 of 669 MB. Too little memory.", DictationWords.download(model(SpeechModelState.Paused(0uL, "Too little memory."))))
        assertNull(DictationWords.download(model(SpeechModelState.Ready)))
        assertEquals("669 MB, by NVIDIA (CC BY 4.0). Speech becomes text on this device only.", DictationWords.hint(model(SpeechModelState.Missing)))
        assertEquals("Aitvaras closed before this recording was text (0:42).", DictationWords.failure(DictationProblem.CLOSED, 42uL))
        assertEquals("This recording couldn't be turned into text (0:42).", DictationWords.failure(DictationProblem.SLOW, 42uL))
        assertEquals("The speech model is missing or damaged (0:42).", DictationWords.failure(DictationProblem.NO_MODEL, 42uL))
    }

    // Text and sound.

    @Test
    fun insertedTextKeepsWhatIsThere() {
        val draft = drafts[other]
        draft.insert("Hello.")
        assertEquals("Hello.", draft.text)
        draft.insert("Again.")
        assertEquals("Hello. Again.", draft.text)
        // Selected backwards.
        draft.selected = TextRange(6, 0)
        draft.insert("Bye")
        assertEquals("Bye Again.", draft.text)
        // An emoji is two units; a selection past the end is the end.
        draft.text = "👍"
        draft.selected = TextRange(40)
        draft.insert("ok")
        assertEquals("👍 ok", draft.text)
        assertEquals(5, draft.takeCaret())
        assertNull(draft.takeCaret())
    }

    private val uniffi = DictatedTerm(4u, 6u, "Uni FFI")

    private fun Draft.marked() = corrected.map { text.substring(it.start, it.end) }

    @Test
    fun aMarkMovesWithItsWordAndGoesWithAnEdit() {
        val draft = drafts[other]
        draft.text = "👍 Well"
        draft.insert("the UniFFI part", listOf(uniffi))
        assertEquals("👍 Well the UniFFI part", draft.text)
        assertEquals(listOf("UniFFI"), draft.marked())
        draft.text = "So 👍 Well the UniFFI part"
        draft.text += ", then"
        assertEquals(listOf("UniFFI"), draft.marked())
        draft.selected = TextRange(0, 2)
        draft.insert("the UniFFI one", listOf(uniffi))
        assertEquals("the UniFFI one 👍 Well the UniFFI part, then", draft.text)
        assertEquals(setOf(4, 27), draft.corrected.map { it.start }.toSet())
        draft.text = "the UnFFI one 👍 Well the UniFFI part, then"
        assertEquals(listOf(26), draft.corrected.map { it.start })
        draft.text = "the UnFFI one 👍 Well the UniFFIs part, then"
        assertEquals(emptyList<String>(), draft.marked())
    }

    @Test
    fun undoPutsBackWhatWasHeard() {
        val draft = drafts[other]
        draft.insert("the UniFFI part", listOf(uniffi))
        assertNull("the cursor stands after it all", draft.pointed)
        draft.selected = TextRange(6)
        val term = draft.pointed!!
        draft.undo(term)
        assertEquals("the Uni FFI part", draft.text)
        assertEquals(11, draft.takeCaret())
        assertEquals(emptyList<String>(), draft.marked())
        // A second press of the same button.
        draft.undo(term)
        assertEquals("the Uni FFI part", draft.text)
    }

    @Test
    fun whatMayBeAddedToAList() {
        fun problem(typed: String, most: Int = 3) = WordList.problem(typed, listOf("Redis"), most, 10)
        assertNull(problem("  Uni   FFI "))
        assertEquals("Uni FFI", WordList.trimmed("  Uni   FFI "))
        assertEquals("This word is there already.", problem(" Redis "))
        assertEquals("At most 1 words.", problem("Kafka", most = 1))
        assertEquals("At least 2 characters.", problem("a"))
        assertEquals("At most 10 characters.", problem("abcdefghijk"))
        assertEquals("A word needs a letter or a number.", problem("--"))
    }

    @Test
    fun theWaveShowsTheLatest() {
        assertEquals(listOf(0f, 1f, 0.5f), shownLevels(listOf(1f, 0.5f), 3, false))
        assertEquals(listOf(0.5f, 0.2f), shownLevels(listOf(1f, 0.5f, 0.2f), 2, false))
        assertEquals(listOf(0.5f, 0f, 0f, 0f, 0f, 0.5f), shownLevels(listOf(1f, 0.5f), 6, true))
        assertEquals(emptyList<Float>(), shownLevels(listOf(1f), 0, true))
    }
}
