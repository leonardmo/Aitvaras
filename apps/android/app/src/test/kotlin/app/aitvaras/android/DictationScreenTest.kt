package app.aitvaras.android

import android.Manifest
import android.provider.Settings
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsNotFocused
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isFocused
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextInputSelection
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.text.TextRange
import app.aitvaras.android.device.MicrophoneProblem
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.device.askWhileShown
import app.aitvaras.android.session.CommandPanel
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SuggestedCommand
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.Dock
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.ui.ErrorNote
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.LocalErrorNote
import app.aitvaras.android.ui.Member
import app.aitvaras.android.ui.chat.TerminalKeyView
import app.aitvaras.android.ui.chat.WaitingOver
import app.aitvaras.android.ui.chats.Reach
import app.aitvaras.android.ui.rememberBlurSource
import app.aitvaras.android.ui.settings.DictationGroup
import app.aitvaras.android.ui.settings.WordsGroup
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSystemClock
import uniffi.aitvaras_ffi.CardDeskInterface
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.CommandRow
import uniffi.aitvaras_viewmodels.CommandState
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.DictatedTerm
import uniffi.aitvaras_viewmodels.DictationProblem
import uniffi.aitvaras_viewmodels.DictationRecording
import uniffi.aitvaras_viewmodels.DictationStage
import uniffi.aitvaras_viewmodels.DictationView
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.QuestionView
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SpeechModel
import uniffi.aitvaras_viewmodels.SpeechModelState
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.WaitingCard
import uniffi.aitvaras_viewmodels.WaitingPlace
import uniffi.aitvaras_viewmodels.WaitingShown
import uniffi.aitvaras_viewmodels.WaitingView

/** Dictation as the user presses it: the dock with its composer and Send, over a core and a microphone that only do what the test says. */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class DictationScreenTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private class Desk : CardDeskInterface {
        var view = WaitingView(null, 0u, null)
        override fun update(places: List<WaitingPlace>, openChat: String?, devices: UInt) = view
        override fun view() = view
        override fun open() = view
        override fun putAway() = view
        override fun next() = view
        override fun answer(turn: ULong) = true
    }

    private val phone = SilentCore()
    private val mac = SilentRemote()
    private val microphone = FakeMicrophone()
    private val desk = Desk()
    private val context = RuntimeEnvironment.getApplication()

    private fun chat(id: String) = ChatSummary(
        id, "p", "Chat $id", "bug", false, "Codex", ChatAgent.CODEX, null, ChatState.SEEN, false, 1uL, ChatMode.ASK, true, null, null, emptyList(), null, parent = null, model = "m", effort = "high",
    )

    /** Its list of chats is empty: what a listed chat runs with is asked of the core, which a test on the JVM can't. */
    private fun session(): Session {
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES", Manifest.permission.RECORD_AUDIO)
        phone.remotes["mac"] = mac
        val session = Session(
            phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Main.immediate), foldedStatus = { _, _ -> null }, nextStart = { _, _ -> null }, cardDesk = { desk }, microphone = microphone,
        )
        val connecting = CoroutineScope(Dispatchers.Main.immediate).async { session.connect(NoKeys, File("peers"), "Phone", "0") }
        compose.waitUntil { connecting.isCompleted }
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "Laptop", true, DeviceLink.ONLINE, null, false, null, true)))))
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(ProjectRow("p", "P", true, null, null, null, null, null)))))
        mac.chats!!.onPatches(listOf(ChatsPatch.Reset(emptyList())))
        model(SpeechModelState.Ready)
        compose.waitForIdle()
        return session
    }

    private fun model(state: SpeechModelState, vararg recordings: DictationRecording) {
        phone.dictation.onDictation(DictationView(SpeechModel("Parakeet v3", 668_757_119uL, state), recordings.toList()))
        compose.waitForIdle()
    }

    private fun stage(stage: DictationStage, place: DraftPlace = DraftPlace.Chat("a")) = model(SpeechModelState.Ready, DictationRecording("r1", place, 42uL, stage))

    private fun Session.opened(id: String) = compose.runOnIdle { open(devices.first(), id) }

    private fun show(session: Session) = compose.setContent {
        AitvarasTheme(dark = false) {
            CompositionLocalProvider(LocalDock provides remember { DockState() }) {
                Box(Modifier.fillMaxSize()) {
                    WaitingOver(session) { 0 }
                    Dock(session, rememberBlurSource(), LocalDock.current)
                }
            }
        }
    }

    private fun button(name: String) = compose.onNodeWithContentDescription(name)
    private fun line(words: String) = compose.onNodeWithText(words)

    /** Whether something on the screen keeps it lit. */
    private fun staysOn(): Boolean {
        fun any(view: View): Boolean = view.keepScreenOn || (view is ViewGroup && (0 until view.childCount).any { any(view.getChildAt(it)) })
        return any(compose.activity.window.decorView)
    }

    @Test
    fun theFieldGivesWayToTheRecordingAndGetsItsText() {
        val session = session()
        session.opened("a")
        show(session)
        compose.onNode(hasSetTextAction()).performTextInput("Fix the, please")
        compose.onNode(hasSetTextAction()).performTextInputSelection(TextRange(7))
        assertFalse(staysOn())
        button("Dictate").performClick()
        compose.waitUntil { microphone.listens }
        compose.onNode(hasSetTextAction()).assertDoesNotExist()
        button("Discard recording").assertExists()
        button("Recording").assertExists()
        assertTrue(staysOn())
        button("Stop and insert text").performClick()
        compose.waitUntil { "finish r1 false" in phone.dictated }
        line("Transcribing…").assertExists()
        assertFalse(staysOn())
        button("Send").assertIsNotEnabled()
        button("Dictate").assertIsNotEnabled()
        stage(DictationStage.Text("flaky test", emptyList(), false))
        line("Fix the flaky test, please").assertExists()
        // The cursor stands after it.
        compose.onNode(hasSetTextAction()).performTextInput(" now")
        line("Fix the flaky test now, please").assertExists()
    }

    /** composer.md, "Corrected terms". */
    @Test
    fun aCorrectedTermSaysWhatWasHeardAndGoesBack() {
        val session = session()
        session.opened("a")
        show(session)
        button("Dictate").performClick()
        compose.waitUntil { microphone.listens }
        button("Stop and insert text").performClick()
        compose.waitUntil { "finish r1 false" in phone.dictated }
        stage(DictationStage.Text("the UniFFI part", listOf(DictatedTerm(4u, 6u, "Uni FFI")), false))
        line("Heard: Uni FFI").assertDoesNotExist()
        compose.onNode(hasSetTextAction()).performTextInputSelection(TextRange(6))
        line("Heard: Uni FFI").assertExists()
        line("Undo").performClick()
        line("the Uni FFI part").assertExists()
        line("Heard: Uni FFI").assertDoesNotExist()
    }

    @Test
    fun wordsAreAddedAndRemoved() {
        val changes = mutableListOf<String>()
        fun row(json: String) = SettingRow(
            "dictation.words", "Your words", "Names and terms.", SettingsPage.DICTATION, "Words", SettingScope.ALL_DEVICES, SettingSensitivity.USER_ONLY, SettingControl.Words(200u, 60u), json, false,
        )
        compose.setContent { AitvarasTheme(dark = false) { Column { WordsGroup(row("[\"Redis\"]")) { changes += it } } } }
        val field = compose.onNode(hasSetTextAction())
        field.performTextInput("Redis")
        field.performImeAction()
        line("This word is there already.").assertExists()
        field.performTextReplacement(" UniFFI ")
        line("This word is there already.").assertDoesNotExist()
        field.performImeAction()
        button("Remove Redis").performClick()
        assertEquals(listOf("[\"Redis\",\"UniFFI\"]", "[]"), changes)
    }

    /** #721: a message to a chat whose turn runs waits there for its end, dictated or not. */
    @Test
    fun sendGoesToTheChatItWasPressedInAlsoDuringATurn() {
        val session = session()
        session.opened("a")
        show(session)
        val live = TranscriptLive(state = ChatState.RUNNING, queue = emptyList(), stop = null, nextWakeupMs = null)
        mac.transcripts["a"]!!.onPatches(listOf(TranscriptPatch.Reset(emptyList(), 0uL, 0uL, live, null)))
        compose.waitForIdle()
        button("Stop").assertExists()
        button("Dictate").performClick()
        compose.waitUntil { microphone.listens }
        button("Send").assertIsEnabled().performClick()
        compose.waitUntil { "finish r1 true" in phone.dictated }
        session.opened("b")
        stage(DictationStage.Transcribing(true))
        assertEquals(emptyList<Pair<String, String>>(), mac.messages)
        stage(DictationStage.Text("Run the tests", emptyList(), true))
        assertEquals(listOf("a" to "Run the tests"), mac.messages)
        assertEquals("", session.drafts[DraftPlace.Chat("a")].text)
        assertEquals("the user isn't pulled back", "b", session.chat?.id)
    }

    /** What was typed while the dictated message was on its way stays. */
    @Test
    fun aFailedSendKeepsTheText() {
        val session = session()
        session.opened("a")
        show(session)
        mac.sends = CompletableDeferred<Unit>().apply { completeExceptionally(IllegalStateException("offline")) }
        button("Dictate").performClick()
        compose.waitUntil { microphone.listens }
        button("Send").performClick()
        compose.waitUntil { "finish r1 true" in phone.dictated }
        stage(DictationStage.Text("Run the tests", emptyList(), true))
        assertEquals("Run the tests", session.drafts[DraftPlace.Chat("a")].text)
    }

    @Test
    fun aNewChatStartsWithWhatWasSaid() {
        val session = session()
        compose.runOnIdle { session.startNewChat() }
        show(session)
        val new = session.newChat!!
        compose.waitUntil { new.canStartOnceWritten }
        button("Dictate").performClick()
        compose.waitUntil { microphone.listens }
        button("Send").assertIsEnabled().performClick()
        compose.waitUntil { "finish r1 true" in phone.dictated }
        assertEquals(0, mac.started.size)
        stage(DictationStage.Text("Plan the week", emptyList(), true), new.written.place)
        assertEquals(1, mac.started.size)
        assertEquals("the message is with the chat that starts", "Plan the week", new.draft)
    }

    /** #707: a card of another chat may come at any time. Nothing of the recording is under it. */
    @Test
    fun aCardOfAnotherChatLeavesTheRecordingInReach() {
        val session = session()
        session.opened("a")
        show(session)
        button("Dictate").performClick()
        compose.waitUntil { microphone.listens }
        val card = TranscriptRow(1u, TranscriptItem.Approval("r", "card", "Bash", "", """{"command":"ls"}""", emptyList(), false, null, false, true, null, null))
        for (view in listOf(
            WaitingView("1 chat needs you", 1u, null),
            WaitingView("1 chat needs you", 1u, WaitingShown(1uL, "mac", "Laptop", chat("b"), WaitingCard.Row(card), null, true, null)),
        )) {
            desk.view = view
            compose.runOnIdle { session.waiting.look() }
            compose.waitForIdle()
            assertTrue("still records", microphone.listens)
            button("Recording").assertExists()
            button("Send").assertIsEnabled()
        }
        button("Discard recording").performClick()
        compose.waitUntil { "discard r1" in phone.dictated }
        compose.onNode(hasSetTextAction()).assertExists()
    }

    @Test
    fun leavingTheChatEndsTheRecording() {
        val session = session()
        session.opened("a")
        show(session)
        button("Dictate").performClick()
        compose.waitUntil { microphone.listens }
        session.opened("b")
        compose.waitUntil { "finish r1 false" in phone.dictated }
        assertFalse(microphone.listens)
    }

    private val command = CommandRow("r1", "a", 4uL, "sudo true", "website", 1uL, null, true, CommandState.Running)

    private fun Session.opensTerminal() = compose.runOnIdle {
        devices.first().commands.show(listOf(command))
        devices.first().commands.open(command)
    }

    /** The whole app never becomes idle in a test, so the clock is moved by hand. */
    private fun showApp(session: Session) {
        compose.mainClock.autoAdvance = false
        compose.setContent { AitvarasTheme(dark = false) { Member(session) } }
        compose.mainClock.advanceTimeBy(1_500)
    }

    /** The terminal covers the wave and the mic. */
    @Test
    fun openingTheTerminalEndsTheRecordingAndTheTextTakesNoKeys() {
        val session = session()
        session.opened("a")
        showApp(session)
        val field = compose.onNode(hasSetTextAction() and hasContentDescription("Message"))
        field.performTextInput("Hi")
        field.assertIsFocused()
        button("Dictate").performClick()
        compose.waitUntil { compose.mainClock.advanceTimeByFrame(); microphone.listens }
        session.opensTerminal()
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitUntil { "finish r1 false" in phone.dictated }
        assertFalse(microphone.listens)
        phone.dictation.onDictation(DictationView(SpeechModel("Parakeet v3", 668_757_119uL, SpeechModelState.Ready), listOf(DictationRecording("r1", DraftPlace.Chat("a"), 42uL, DictationStage.Text("there", emptyList(), false)))))
        compose.mainClock.advanceTimeBy(1_500)
        assertEquals("Hi there", session.drafts[DraftPlace.Chat("a")].text)
        field.assertIsNotFocused()
        session.closesTerminal()
        button("Dictate").performClick()
        compose.waitUntil { compose.mainClock.advanceTimeByFrame(); microphone.listens }
    }

    private fun Session.closesTerminal() {
        compose.runOnIdle { devices.first().commands.close("a") }
        compose.mainClock.advanceTimeBy(1_500)
    }

    /** A password typed there never ends up in the message. */
    @Test
    fun theMessageLosesTheKeyboardToTheTerminal() {
        val session = session()
        session.opened("a")
        showApp(session)
        val field = compose.onNode(hasSetTextAction() and hasContentDescription("Message"))
        field.performTextInput("Hi")
        field.assertIsFocused()
        session.opensTerminal()
        compose.mainClock.advanceTimeBy(1_500)
        field.assertIsNotFocused()
        field.performSemanticsAction(SemanticsActions.RequestFocus)
        compose.mainClock.advanceTimeBy(100)
        field.assertIsNotFocused()
        session.closesTerminal()
        field.performClick()
        compose.mainClock.advanceTimeBy(500)
        field.assertIsFocused()
    }

    /** The same for a field in the chat, and for what a connected keyboard would press. */
    @Test
    fun nothingInTheChatKeepsTheKeyboardUnderTheTerminal() {
        val session = session()
        session.opened("a")
        val live = TranscriptLive(state = ChatState.RUNNING, queue = emptyList(), stop = null, nextWakeupMs = null)
        val question = TranscriptItem.Questions("q", listOf(QuestionView("q", "Which color?", emptyList(), false, true)), false, true)
        mac.transcripts["a"]!!.onPatches(listOf(TranscriptPatch.Reset(listOf(TranscriptRow(1uL, question)), 1uL, 0uL, live, null)))
        showApp(session)
        val answer = compose.onNode(hasSetTextAction() and hasContentDescription("Your own answer"))
        answer.performTextInput("Red")
        answer.assertIsFocused()
        session.opensTerminal()
        compose.mainClock.advanceTimeBy(1_500)
        answer.assertIsNotFocused()
        answer.performSemanticsAction(SemanticsActions.RequestFocus)
        button("Back").performSemanticsAction(SemanticsActions.RequestFocus)
        compose.mainClock.advanceTimeBy(100)
        answer.assertIsNotFocused()
        button("Back").assertIsNotFocused()
        compose.onNode(isRoot()).performKeyInput { pressKey(Key.Tab) }
        compose.mainClock.advanceTimeBy(100)
        compose.onAllNodes(isFocused() and hasClickAction()).assertCountEquals(1)
        button("Back").assertIsNotFocused()
        session.closesTerminal()
        answer.performSemanticsAction(SemanticsActions.RequestFocus)
        compose.mainClock.advanceTimeBy(100)
        answer.assertIsFocused()
    }

    /** The terminal covers the dock, and the error bar with it, so the page has the bar. */
    @Test
    fun anErrorShowsOverTheTerminal() {
        val session = session()
        session.opened("a")
        compose.mainClock.autoAdvance = false
        var error by mutableStateOf<String?>("Studio is offline.")
        compose.setContent {
            AitvarasTheme(dark = false) { CompositionLocalProvider(LocalErrorNote provides error?.let { ErrorNote(it) { error = null } }) { Member(session) } }
        }
        compose.mainClock.advanceTimeBy(1_500)
        line("Studio is offline.").assertExists()
        session.opensTerminal()
        compose.mainClock.advanceTimeBy(1_500)
        val terminal = hasAnyAncestor(SemanticsMatcher.expectValue(SemanticsProperties.PaneTitle, "Terminal"))
        compose.onNode(hasText("Studio is offline.")).assert(terminal)
        compose.onNode(hasText("Dismiss") and hasClickAction()).performClick()
        compose.mainClock.advanceTimeBy(500)
        line("Studio is offline.").assertDoesNotExist()
        assertTrue("the terminal stays", session.terminal != null)
    }

    private fun keyView(): View {
        fun find(view: View): View? = view.takeIf { it is TerminalKeyView } ?: (view as? ViewGroup)?.let { group -> (0 until group.childCount).firstNotNullOfOrNull { find(group.getChildAt(it)) } }
        return find(compose.activity.window.decorView)!!
    }

    /** A connected keyboard's key, long enough after the last change that no double press is meant. */
    private fun press(code: Int) {
        ShadowSystemClock.advanceBy(Duration.ofSeconds(1))
        compose.mainClock.advanceTimeBy(1_000)
        compose.runOnUiThread { for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) compose.activity.dispatchKeyEvent(KeyEvent(action, code)) }
        compose.mainClock.advanceTimeBy(1_000)
    }

    private fun typing(): Session {
        val session = session()
        session.opened("a")
        showApp(session)
        session.opensTerminal()
        compose.mainClock.advanceTimeBy(1_500)
        compose.runOnUiThread { keyView().requestFocus() }
        compose.mainClock.advanceTimeBy(100)
        press(KeyEvent.KEYCODE_Y)
        assertTrue("the command has the keys", keyView().hasFocus())
        return session
    }

    /** Return was meant for the command that just ended, or whose device just went away. */
    @Test
    fun aStrayReturnStartsAndStopsNothing() {
        val session = typing()
        val commands = session.devices.first().commands
        val changes = listOf(
            { commands.show(listOf(command.copy(state = CommandState.Ended(0), running = false, endedMs = 2uL))) },
            { commands.follow("Laptop", Reach.OFFLINE) },
        )
        for (change in changes) {
            compose.runOnUiThread { commands.show(listOf(command)) }
            compose.mainClock.advanceTimeBy(500)
            compose.runOnUiThread { keyView().requestFocus() }
            press(KeyEvent.KEYCODE_Y)
            assertTrue(keyView().hasFocus())
            compose.runOnUiThread { change() }
            repeat(3) { press(KeyEvent.KEYCODE_ENTER) }
            assertFalse("the page has the focus", keyView().hasFocus())
            assertEquals(emptyList<Any>(), mac.clicks)
            assertEquals(emptyList<Any>(), mac.stopped)
        }
    }

    /** Tab reaches every other button, but only a tap starts a command. */
    @Test
    fun noKeyReachesTheButtonsThatStart() {
        val session = typing()
        val commands = session.devices.first().commands
        val asks = SuggestedCommand("a", 4uL, "sudo true")
        for ((change, name) in listOf(
            { commands.show(listOf(command.copy(state = CommandState.Ended(0), running = false, endedMs = 2uL))) } to "Run Again",
            { commands.panels["a"] = CommandPanel.Asks(asks, listOf("Admin rights"), "website") } to "Run",
        )) {
            compose.runOnUiThread { change() }
            compose.mainClock.advanceTimeBy(500)
            val start = compose.onNode(hasText(name) and hasClickAction())
            start.assertExists()
            repeat(8) {
                press(KeyEvent.KEYCODE_TAB)
                start.assertIsNotFocused()
            }
        }
    }

    @Test
    fun backHidesTheTerminalAtOnceAlsoWhileTyping() {
        val session = typing()
        press(KeyEvent.KEYCODE_BACK)
        assertEquals(null, session.terminal)
        assertEquals("the chat stays", "a", session.chat?.id)
    }

    @Test
    fun theFirstPressAsksForTheDownload() {
        val session = session()
        session.opened("a")
        model(SpeechModelState.Missing)
        show(session)
        button("Dictate").performClick()
        line("Download the speech model?").assertExists()
        line("Cancel").performClick()
        line("Download the speech model?").assertDoesNotExist()
        assertEquals(emptyList<String>(), phone.dictated)
        button("Dictate").performClick()
        line("Download").performClick()
        compose.waitUntil { phone.dictated == listOf("download") }
        model(SpeechModelState.Downloading(210_000_000uL))
        line("Speech model: 210 of 669 MB").assertExists()
        line("Pause").performClick()
        compose.waitUntil { phone.dictated.last() == "pause" }
        model(SpeechModelState.Paused(210_000_000uL, "No internet."))
        line("Speech model: 210 of 669 MB. No internet.").assertExists()
        line("Resume").performClick()
        compose.waitUntil { phone.dictated.last() == "download" }
        model(SpeechModelState.Ready)
        line("You can dictate now.").assertExists()
    }

    @Test
    fun aFailedRecordingCanBeTriedAgainOrDeleted() {
        val session = session()
        session.opened("a")
        show(session)
        stage(DictationStage.Failed(DictationProblem.CLOSED))
        line("Aitvaras closed before this recording was text (0:42).").assertExists()
        line("Try Again").performClick()
        compose.waitUntil { phone.dictated.last() == "retry r1" }
        val broken = DictationRecording("r1", DraftPlace.Chat("a"), 42uL, DictationStage.Failed(DictationProblem.NO_MODEL))
        model(SpeechModelState.Missing, broken)
        line("The speech model is missing or damaged (0:42).").assertExists()
        line("Try Again").assertDoesNotExist()
        line("Download").performClick()
        compose.waitUntil { phone.dictated.last() == "download" }
        model(SpeechModelState.Ready, broken)
        line("Try Again").assertExists()
        line("Delete").performClick()
        compose.waitUntil { phone.dictated.last() == "discard r1" }
    }

    @Test
    fun aRefusedMicrophoneLeadsToTheSettings() {
        val session = session()
        session.opened("a")
        microphone.problem = MicrophoneProblem.NotAllowed
        show(session)
        button("Dictate").performClick()
        compose.waitUntil { session.dictation.note != null }
        line("Aitvaras isn't allowed to use the microphone.").assertExists()
        line("Open Settings").performClick()
        val opened = shadowOf(compose.activity).nextStartedActivity
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, opened.action)
        assertEquals("package:${context.packageName}", opened.dataString)
    }

    @Test
    fun withoutTheEngineThereIsNoMic() {
        val session = session()
        session.opened("a")
        show(session)
        phone.dictation.onDictation(DictationView(null, emptyList()))
        compose.waitForIdle()
        button("Dictate").assertDoesNotExist()
    }

    @Test
    fun theSettingsHaveTheModel() {
        val session = session()
        compose.setContent { AitvarasTheme(dark = false) { session.dictation.view?.model?.let { DictationGroup(session.dictation, it) } } }
        for ((state, name, asks) in listOf(
            Triple(SpeechModelState.Missing, "Download", "download"), Triple(SpeechModelState.Downloading(1uL), "Pause", "pause"),
            Triple(SpeechModelState.Paused(1uL, null), "Resume", "download"), Triple(SpeechModelState.Ready, "Remove", "remove"),
        )) {
            model(state)
            line(name).performClick()
            compose.waitUntil { phone.dictated.last() == asks }
        }
        line("669 MB, by NVIDIA (CC BY 4.0). Speech becomes text on this device only.").assertExists()
        line("Licenses…").assertExists()
    }

    /** The phone's language changes under the question: nobody will ever answer it. */
    @Test
    fun aQuestionWhoseScreenGoesIsNo() {
        val asked = CoroutineScope(Dispatchers.Main.immediate).async { compose.activity.askWhileShown(Manifest.permission.RECORD_AUDIO) }
        compose.waitForIdle()
        assertFalse(asked.isCompleted)
        compose.activityRule.scenario.recreate()
        compose.waitUntil { asked.isCompleted }
        assertFalse(runBlocking { asked.await() })
    }
}
