package app.aitvaras.android

import android.content.ClipData
import android.content.ClipboardManager
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onLast
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import androidx.core.view.children
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.CommandPanel
import app.aitvaras.android.session.Commands
import app.aitvaras.android.session.PictureKey
import app.aitvaras.android.session.PictureOffer
import app.aitvaras.android.session.Pictures
import app.aitvaras.android.session.RunOffer
import app.aitvaras.android.session.SuggestedCommand
import app.aitvaras.android.session.TerminalHead
import app.aitvaras.android.session.TerminalOutput
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.chat.LINE_END
import app.aitvaras.android.ui.chat.MarkdownView
import app.aitvaras.android.ui.chat.OutputLines
import app.aitvaras.android.ui.chat.RowActions
import app.aitvaras.android.ui.chat.TerminalFrame
import app.aitvaras.android.ui.chat.TerminalKeyView
import app.aitvaras.android.ui.chat.TerminalKeys
import app.aitvaras.android.ui.chat.TerminalLook
import app.aitvaras.android.ui.chat.TerminalPage
import app.aitvaras.android.ui.chat.TranscriptRowView
import app.aitvaras.android.ui.chat.clock
import app.aitvaras.android.ui.chat.joined
import app.aitvaras.android.ui.chat.place
import app.aitvaras.android.ui.chats.Reach
import app.aitvaras.tokens.AitvarasTokens as T
import kotlin.random.Random
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.CommandRow
import uniffi.aitvaras_viewmodels.CommandStart
import uniffi.aitvaras_viewmodels.CommandState
import uniffi.aitvaras_viewmodels.CommandStop
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.ImageSource
import uniffi.aitvaras_viewmodels.Markdown
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.TerminalColor
import uniffi.aitvaras_viewmodels.TerminalCursor
import uniffi.aitvaras_viewmodels.TerminalInput
import uniffi.aitvaras_viewmodels.TerminalKey
import uniffi.aitvaras_viewmodels.TerminalLine
import uniffi.aitvaras_viewmodels.TerminalPatch
import uniffi.aitvaras_viewmodels.TerminalSpan
import uniffi.aitvaras_viewmodels.TerminalStyle
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow

/** Running a command on another device from the phone (D43). */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class CommandsTest {
    @get:Rule
    val compose = createComposeRule()

    private val suggested = SuggestedCommand("c", 4uL, "npm test")
    private val remote = SilentRemote()
    private var time = 10_000L
    private val problems = mutableListOf<Exception>()
    private val commands = Commands(remote, CoroutineScope(Dispatchers.Unconfined), "Home server", { time }) { problems += it }

    private fun row(state: CommandState = CommandState.Running, running: Boolean = true, id: String = "r1") =
        CommandRow(id, "c", 4uL, "npm test", "website", 1uL, if (running) null else 2_000uL, running, state)

    private fun ended(code: Int? = 0) = row(CommandState.Ended(code), running = false)

    private fun plain(change: TerminalStyle.() -> TerminalStyle = { this }) = TerminalStyle(null, null, false, false, false, false, false).change()
    private fun line(text: String, wrapped: Boolean = false) = TerminalLine(listOf(TerminalSpan(text, plain())), wrapped)
    private fun reset(vararg lines: String, cursor: TerminalCursor? = null, takesPaste: Boolean = false) = TerminalPatch.Reset(0uL, lines.map { line(it) }, cursor, takesPaste)

    @Test
    fun whatIsTypedGoesToTheShownCommand() {
        val first = row()
        val second = row(id = "r2")
        commands.show(listOf(first, second))
        commands.open(first)
        lateinit var root: View
        compose.setContent {
            root = LocalView.current
            AitvarasTheme(dark = false) { Box(Modifier.size(360.dp, 740.dp)) { commands.panels["c"]?.let { TerminalPage(commands, "c", it) } } }
        }
        compose.waitForIdle()
        fun find(view: View): TerminalKeyView? = view as? TerminalKeyView ?: (view as? ViewGroup)?.children?.firstNotNullOfOrNull { find(it) }
        fun type() = compose.runOnIdle {
            find(root)!!.onCreateInputConnection(EditorInfo())!!.commitText("x", 1)
        }
        type()
        assertEquals(listOf("r1"), remote.typedInto)
        compose.runOnIdle { commands.open(second) }
        compose.waitForIdle()
        type()
        assertEquals(listOf("r1", "r2"), remote.typedInto)
    }

    /** From the keyboard's own clipboard: no line of it runs before the user said so. */
    @Test
    fun linesTheKeyboardPutsInAreAPaste() {
        commands.show(listOf(row()))
        commands.open(row())
        lateinit var root: View
        compose.setContent {
            root = LocalView.current
            AitvarasTheme(dark = false) { Box(Modifier.size(360.dp, 740.dp)) { commands.panels["c"]?.let { TerminalPage(commands, "c", it) } } }
        }
        compose.waitForIdle()
        fun find(view: View): TerminalKeyView? = view as? TerminalKeyView ?: (view as? ViewGroup)?.children?.firstNotNullOfOrNull { find(it) }
        fun put(text: String, unfinished: Boolean = false) {
            compose.runOnIdle {
                val input = find(root)!!.onCreateInputConnection(EditorInfo())!!
                if (unfinished) input.setComposingText(text, 1).also { input.finishComposingText() } else input.commitText(text, 1)
            }
            compose.waitForIdle()
        }
        for (unfinished in listOf(false, true)) {
            put("cd site\nrm -rf build\n", unfinished)
            compose.onNodeWithText("Paste 2 lines?").assertExists()
            assertEquals(emptyList<TerminalInput>(), remote.typed)
            compose.onNodeWithText("Cancel").performClick()
            compose.onNodeWithText("Paste 2 lines?").assertDoesNotExist()
        }
        put("rm -rf build\n")
        put("ls\r")
        assertEquals("the line end stays out", listOf<TerminalInput>(TerminalInput.Paste("rm -rf build"), TerminalInput.Paste("ls")), remote.typed)
        remote.typed.clear()
        put("a\nb")
        compose.onAllNodesWithText("Paste").onLast().performClick()
        assertEquals(listOf<TerminalInput>(TerminalInput.Paste("a\nb")), remote.typed)
    }

    @Test
    fun aDoubleTapStartsOnceAndStopsNothing() {
        commands.press(suggested)
        assertFalse(remote.clicks.single().confirmed)
        commands.press(suggested)
        assertEquals("the end of a double tap", 1, remote.clicks.size)
        commands.show(listOf(row()))
        commands.stop(row())
        assertTrue(remote.stopped.isEmpty())
        time += 500
        commands.stop(row())
        assertEquals(listOf("r1"), remote.stopped)
        // It runs: a press opens its terminal and starts nothing.
        assertEquals("Show", commands.title(suggested))
        commands.press(suggested)
        assertEquals(1, remote.clicks.size)
        assertEquals(CommandPanel.Run("r1"), commands.panels["c"])
    }

    @Test
    fun aRiskyCommandNeedsASecondTap() {
        remote.answer = { if (it.confirmed) CommandStart.Runs("r1") else CommandStart.Asks(listOf("Admin rights"), "website") }
        commands.press(suggested)
        assertEquals(CommandPanel.Asks(suggested, listOf("Admin rights"), "website"), commands.panels["c"])
        time += 499
        commands.confirm("c")
        assertEquals("too soon", 1, remote.clicks.size)
        time += 1
        commands.confirm("c")
        assertEquals(listOf(false, true), remote.clicks.map { it.confirmed })
        time += 9_000
        commands.confirm("c")
        assertEquals("nothing is asked any more", 2, remote.clicks.size)
    }

    @Test
    fun aRefusalSaysWhy() {
        remote.answer = { throw CoreException.Unreachable("Home server can't be reached.") }
        commands.press(suggested)
        assertEquals(CommandPanel.Failed(suggested, "Home server can't be reached."), commands.panels["c"])
    }

    /** The list was faster than the lost answer: the terminal shows the command, not a failure. */
    @Test
    fun aLostAnswerShowsTheCommandTheListHas() {
        remote.answer = {
            commands.show(listOf(row()))
            throw CoreException.Unreachable("Home server can't be reached.")
        }
        commands.press(suggested)
        assertEquals(CommandPanel.Run("r1"), commands.panels["c"])
        time += 9_000
        // One that was in the list before isn't what this press started.
        val other = SuggestedCommand("c", 5uL, "npm run build")
        remote.answer = { throw CoreException.Unreachable("Home server can't be reached.") }
        commands.press(other)
        assertEquals(CommandPanel.Failed(other, "Home server can't be reached."), commands.panels["c"])
    }

    @Test
    fun whatArrivesNeverStartsOrOpensAnything() {
        commands.show(listOf(row()))
        commands.show(listOf(ended(1)))
        commands.show(emptyList())
        assertTrue(remote.clicks.isEmpty())
        assertTrue(commands.panels.isEmpty())
    }

    @Test
    fun closingKeepsWhatRunsAndForgetsWhatEnded() {
        commands.press(suggested)
        commands.show(listOf(row()))
        commands.close("c")
        assertTrue(remote.forgotten.isEmpty())
        assertEquals("r1", commands.running("c")?.id)
        commands.show(listOf(ended()))
        assertEquals("it ended unseen", "Show", commands.title(suggested))
        commands.press(suggested)
        assertEquals("Run Again", commands.title(suggested))
        commands.close("c")
        assertEquals(listOf("r1"), remote.forgotten)
    }

    @Test
    fun aDoubleTapSendsTheOutputOnce() {
        commands.show(listOf(row()))
        time += 9_000
        remote.outputWaits = CompletableDeferred()
        var sent = 0
        repeat(2) { commands.send(row()) { sent++ } }
        assertEquals(listOf("r1"), remote.outputs)
        remote.outputWaits!!.completeExceptionally(CoreException.NotFound("Gone."))
        assertEquals("it didn't get there", 0, sent)
        // So the button sends again.
        remote.outputWaits = null
        commands.send(row()) { sent++ }
        assertEquals(listOf("r1", "r1") to 1, remote.outputs to sent)
    }

    @Test
    fun runAgainAndSendIgnoreThePressMeantForStop() {
        commands.press(suggested)
        commands.show(listOf(row()))
        time += 9_000
        commands.show(listOf(ended()))
        var sent = 0
        commands.runAgain("c")
        commands.send(ended()) { sent++ }
        assertEquals(1 to 0, remote.clicks.size to sent)
        time += 500
        commands.send(ended()) { sent++ }
        commands.runAgain("c")
        assertEquals(2 to 1, remote.clicks.size to sent)
        assertFalse("a risky one asks again", remote.clicks.last().confirmed)
    }

    @Test
    fun withoutAConnectionNothingIsTypedAndStopWaits() {
        commands.press(suggested)
        commands.show(listOf(row()))
        commands.follow("Home server", Reach.OFFLINE)
        assertEquals("Home server can't be reached. What runs there goes on.", commands.head(row()).title)
        commands.type("r1", TerminalInput.Text("secret"))
        assertTrue(remote.typed.isEmpty())
        time += 1_000
        remote.stop = CommandStop.WAITS
        commands.stop(row())
        assertEquals("Stops as soon as Home server answers", commands.head(row()).title)
        assertEquals(TerminalHead.Foot.Stopping, commands.head(row()).foot)
        commands.follow("Home server", Reach.CURRENT)
        val cant = row(CommandState.CantStop)
        commands.show(listOf(cant))
        assertEquals("it got the Stop", TerminalHead.of(CommandState.CantStop), commands.head(cant))
        val stopped = row(CommandState.StoppedByUser, running = false)
        commands.show(listOf(stopped))
        assertEquals("Stopped by you", commands.head(stopped).title)
    }

    /** The answer to the tap got lost, and the list has the command. */
    @Test
    fun aCommandThatStartedAfterAllIsShown() {
        remote.answer = { throw CoreException.Unreachable("No answer.") }
        commands.press(suggested)
        assertTrue(commands.panels["c"] is CommandPanel.Failed)
        commands.show(emptyList())
        assertTrue(commands.panels["c"] is CommandPanel.Failed)
        commands.show(listOf(ended()))
        assertEquals(CommandPanel.Run(ended().id), commands.panels["c"])
        time += 1_000
        commands.runAgain("c")
        assertTrue("an earlier one is no answer", commands.panels["c"] is CommandPanel.Failed)
    }

    @Test
    fun aRunningCommandThatIsGoneSaysWhy() {
        for ((reach, reason) in listOf(Reach.CURRENT to "It's unknown how this ended: Aitvaras on Home server quit, or the terminal was closed on another device.", Reach.NOT_ALLOWED to "Home server doesn't let this phone use it any more.")) {
            commands.show(listOf(row()))
            commands.open(row())
            if (reach == Reach.CURRENT) commands.show(emptyList()) else commands.follow("Home server", reach)
            assertEquals(CommandPanel.Failed(suggested, reason), commands.panels["c"])
        }
        commands.show(listOf(ended()))
        commands.open(ended())
        commands.show(emptyList())
        assertNull("one that had ended just goes", commands.panels["c"])
    }

    // The output

    @Test
    fun patchesLeadToTheSameLinesAsAFreshLoad() {
        val random = Random(4)
        repeat(50) {
            val output = TerminalOutput()
            var lines = emptyList<String>()
            var first = 0
            output.apply(listOf(reset()))
            repeat(40) {
                val from = random.nextInt(lines.size + 1)
                val new = List(random.nextInt(5)) { "é".repeat(random.nextInt(4)) }
                output.apply(listOf(TerminalPatch.Lines((first + from).toULong(), new.map { line(it) })))
                val gone = random.nextInt((lines.take(from) + new).size / 3 + 1)
                lines = (lines.take(from) + new).drop(gone)
                first += gone
                output.apply(listOf(TerminalPatch.Trim(first.toULong())))
                assertEquals(lines, output.lines.map { it.spans.single().text })
                assertEquals(first.toULong(), output.first)
            }
        }
    }

    @Test
    fun linesThatFitNothingChangeNothing() {
        val output = TerminalOutput()
        output.apply(listOf(reset("one"), TerminalPatch.Trim(1uL), TerminalPatch.Lines(1uL, listOf(line("two")))))
        output.apply(listOf(TerminalPatch.Lines(0uL, listOf(line("x"))), TerminalPatch.Lines(90uL, listOf(line("x")))))
        assertEquals(listOf("two"), output.lines.map { it.spans.single().text })
    }

    @Test
    fun newOutputCanBeSentAgain() {
        val output = TerminalOutput()
        output.apply(listOf(reset("one")))
        val late = output.sending()
        output.apply(listOf(TerminalPatch.Lines(1uL, listOf(line("two")))))
        late()
        assertFalse("lines came meanwhile", output.sent)
        output.sending()()
        assertTrue(output.sent)
        output.apply(listOf(reset("much more")))
        assertFalse(output.sent)
    }

    @Test
    fun aCopyHasTheProgramsLineEndsOnly() {
        val text = listOf(line("https://exam", wrapped = true), line("ple.org"), line("end")).map { TerminalLook.text(it).text }
        assertEquals("https://example.org\nend", joined(text.joinToString("")))
        assertEquals("https://example.org\nend", joined(text.joinToString("\n")))
        assertEquals("part", joined("part"))
    }

    @Test
    fun outputCannotHideTextInTheColorOfItsGround() {
        val black = TerminalColor.Rgb(0u, 0u, 0u)
        val white = TerminalColor.Rgb(255u, 255u, 255u)
        for (style in listOf(plain { copy(color = black, background = black) }, plain { copy(color = white, background = white) }, plain { copy(color = black) }, plain { copy(background = white, inverse = true) })) {
            val shown = TerminalLook.style(style)
            val back = shown.background.takeIf { it != Color.Unspecified } ?: T.Color.Surface.terminal.light
            assertTrue("$style", TerminalLook.contrast(shown.color, back) >= 3)
        }
    }

    @Test
    fun theCaretCountsColumnsNotCharacters() {
        assertEquals(1 to 2, TerminalLook.place("日本$LINE_END", 2))
        assertEquals(2 to 4, TerminalLook.place("日本$LINE_END", 9))
        assertEquals(0 to 0, TerminalLook.place("$LINE_END", 3))
        assertEquals("0:08", clock(8))
        assertEquals("1:02:10", clock(3_730))
        assertEquals("On Home server, in the folder website. With your rights there, outside the sandbox.", place("Home server", "website"))
    }

    // The keyboard

    private val typed = mutableListOf<TerminalInput>()
    private val putIn = mutableListOf<String>()
    private val keys = TerminalKeys({ putIn += it }) { typed += it }

    @Test
    fun theKeyboardLearnsAndSuggestsNothing() {
        val view = TerminalKeyView(RuntimeEnvironment.getApplication())
        assertFalse(view.onCheckIsTextEditor())
        assertNull("a command that ended takes none", view.onCreateInputConnection(EditorInfo()))
        view.keys = keys
        val info = EditorInfo()
        val input = view.onCreateInputConnection(info)!!
        val off = android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or android.text.InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        assertEquals(off, info.inputType and off)
        assertTrue(info.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0)
        input.commitText("ls", 1)
        // A syllable goes once it is finished.
        input.setComposingText("ㅎ", 1)
        input.setComposingText("하", 1)
        input.finishComposingText()
        input.deleteSurroundingText(1, 0)
        input.commitText("a", 1)
        input.commitText("\n", 1)
        input.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
        input.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL))
        val expected = listOf(
            TerminalInput.Text("ls"), TerminalInput.Text("하"), TerminalInput.Key(TerminalKey.BACKSPACE), TerminalInput.Text("a"), TerminalInput.Key(TerminalKey.ENTER),
            TerminalInput.Key(TerminalKey.BACKSPACE),
        )
        assertEquals(expected, typed)
        assertEquals("the keyboard can't read it back", "", input.getTextBeforeCursor(10, 0))
    }

    @Test
    fun controlHoldsForTheNextKey() {
        keys.control = true
        keys.text("c")
        keys.text("c")
        keys.control = true
        keys.key(TerminalKey.UP)
        keys.text("x")
        assertEquals(listOf(TerminalInput.Control("c"), TerminalInput.Text("c"), TerminalInput.Key(TerminalKey.UP), TerminalInput.Text("x")), typed)
    }

    @Test
    fun aRealKeyboardWorksToo() {
        fun press(code: Int, meta: Int = 0) = keys.pressed(KeyEvent(0, 0, KeyEvent.ACTION_DOWN, code, 0, meta))
        assertTrue(press(KeyEvent.KEYCODE_C, KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON))
        assertTrue(press(KeyEvent.KEYCODE_TAB, KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON))
        assertTrue(press(KeyEvent.KEYCODE_ESCAPE))
        assertFalse("Back is Android's", press(KeyEvent.KEYCODE_BACK))
        assertFalse(press(KeyEvent.KEYCODE_VOLUME_UP))
        assertEquals(listOf(TerminalInput.Control("c"), TerminalInput.Key(TerminalKey.BACK_TAB), TerminalInput.Key(TerminalKey.ESCAPE)), typed)
    }

    // On the screen

    @Test
    fun onlyAnOfferedCommandHasTheButton() {
        fun block(code: String, runs: Boolean) = MdBlock(0u, 0u, null, MdBlockKind.Code("bash", code, false, runs))
        compose.setContent {
            AitvarasTheme(dark = false) { MarkdownView(listOf(block("npm test", true), block("$ ls", false)), Color.Black) { RunOffer(commands, SuggestedCommand("c", 4uL, it)) } }
        }
        compose.onNodeWithText("Run on Home server").performClick()
        assertEquals("npm test", remote.clicks.single().command)
        commands.show(listOf(row()))
        compose.onNodeWithText("Show").assertExists()
    }

    /** An answer's row passes both on, each with the row it stands in. */
    @Test
    fun anAnswersCommandAndPictureCanBothBeHad() {
        val asked = mutableListOf<ULong>()
        val pictures = Pictures(CoroutineScope(Dispatchers.Unconfined))
        val actions = object : RowActions by FollowTest.None {
            override fun offer(seq: ULong, command: String) = RunOffer(commands, SuggestedCommand("c", seq, command))
            override fun picture(seq: ULong, source: ImageSource.Elsewhere) = PictureOffer(pictures, PictureKey("c", seq, source), { asked += seq; awaitCancellation() }) {}
        }
        val large = ImageSource.Elsewhere("a.png", 800u, 400u, 3_200_000uL, "1", false)
        val answer = Markdown("", listOf(MdBlockKind.Code("bash", "npm test", false, true), MdBlockKind.Image("The chart", large, null)).map { MdBlock(0u, 0u, null, it) })
        compose.setContent { AitvarasTheme(dark = false) { TranscriptRowView(TranscriptRow(4uL, TranscriptItem.Assistant(answer, false)), { CardInputs() }, actions) } }
        compose.onNodeWithText("Run on Home server").performClick()
        compose.onNodeWithContentDescription("The chart. Show Picture (3.2 MB)").performClick()
        compose.runOnIdle {
            assertEquals(listOf("npm test" to 4uL), remote.clicks.map { it.command to it.seq })
            assertEquals(listOf(4uL), asked)
        }
    }

    @Test
    fun theLinesStayInOrderAlsoWhenThereAreFewer() {
        val output = TerminalOutput()
        output.apply(listOf(reset("one", "two", "three")))
        compose.setContent { AitvarasTheme(dark = false) { OutputLines(output, "Output", true, {}, false, { _, _ -> }, {}) } }
        fun top(text: String) = compose.onNode(hasText(text, substring = true)).fetchSemanticsNode().boundsInRoot.top
        assertTrue(top("one") < top("two") && top("two") < top("three"))

        // The oldest go, and the newest are written anew.
        output.apply(listOf(TerminalPatch.Trim(1uL), TerminalPatch.Lines(2uL, listOf(line("four"), line("five")))))
        compose.waitForIdle()
        compose.onNode(hasText("one", substring = true)).assertDoesNotExist()
        compose.onNode(hasText("three", substring = true)).assertDoesNotExist()
        assertTrue(top("two") < top("four") && top("four") < top("five"))

        output.apply(listOf(reset("six")))
        compose.waitForIdle()
        compose.onNode(hasText("six", substring = true)).assertExists()
        compose.onNode(hasText("five", substring = true)).assertDoesNotExist()
    }

    @Test
    fun thePageShowsTheOutputAndTakesKeys() {
        commands.press(suggested)
        commands.show(listOf(row()))
        var panel by mutableStateOf(commands.panels["c"]!!)
        compose.setContent { AitvarasTheme(dark = false) { TerminalPage(commands, "c", panel) } }
        compose.waitForIdle()
        compose.runOnIdle { remote.terminal!!.onPatches(listOf(reset("Need a package", "Ok to proceed? (y) ", cursor = TerminalCursor(1uL, 19u)))) }
        compose.onNode(hasText("Ok to proceed?", substring = true)).assertExists()
        compose.onNodeWithText(place("Home server", "website")).assertExists()
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()
        val (columns, rows) = remote.sizes.last()
        assertTrue("$columns x $rows", columns in 30..60 && rows in 15..60)
        compose.onNodeWithContentDescription("Control").performClick()
        compose.onNodeWithContentDescription("Escape").performClick()
        compose.onNodeWithContentDescription("Up").performClick()
        assertEquals(listOf(TerminalInput.Key(TerminalKey.ESCAPE), TerminalInput.Key(TerminalKey.UP)), remote.typed)

        // One line goes in without its end; several ask first.
        val clipboard = RuntimeEnvironment.getApplication().getSystemService(ClipboardManager::class.java)
        clipboard.setPrimaryClip(ClipData.newPlainText("", "y\n"))
        compose.onNodeWithContentDescription("Paste").performClick()
        assertEquals(TerminalInput.Paste("y"), remote.typed.last())
        clipboard.setPrimaryClip(ClipData.newPlainText("", "a\nb\n"))
        compose.onNodeWithContentDescription("Paste").performClick()
        assertEquals(TerminalInput.Paste("y"), remote.typed.last())
        compose.onNodeWithText("Paste 2 lines?").assertExists()
        compose.onNodeWithText("Cancel").performClick()

        // Without a connection there are no keys, and Stop is still there.
        commands.follow("Home server", Reach.OFFLINE)
        compose.onNodeWithContentDescription("Escape").assertDoesNotExist()
        time += 1_000
        remote.stop = CommandStop.WAITS
        compose.onNodeWithText("Stop").performClick()
        compose.onNodeWithText("Stop").assertIsNotEnabled()
        commands.follow("Home server", Reach.CURRENT)
        commands.show(listOf(ended(1)))
        compose.onNodeWithText("Ended with code 1").assertExists()
        time += 1_000
        compose.onNodeWithText("Send to Chat").performClick()
        compose.onNodeWithText("Sent").assertExists()
        assertEquals(listOf("r1"), remote.outputs)
        assertTrue(problems.isEmpty())
    }

    @Test
    @Config(qualifiers = "w740dp-h360dp-land-xhdpi")
    fun typingOnAPhoneHeldSidewaysKeepsTheRoomForTheOutput() {
        var typing by mutableStateOf(true)
        compose.setContent { AitvarasTheme(dark = false) { TerminalFrame(TerminalHead.failed("Why"), "npm test", "Home server", typing = typing, close = {}) } }
        compose.onNodeWithContentDescription("Close the terminal").assertDoesNotExist()
        typing = false
        compose.onNodeWithContentDescription("Close the terminal").assertExists()
    }

    /** Android takes the focus, and the keyboard with it, from a view without a size. */
    @Test
    fun theKeyboardStaysWhenTheOutputHasNoRoom() {
        commands.press(suggested)
        commands.show(listOf(row()))
        lateinit var root: View
        compose.setContent {
            root = LocalView.current
            AitvarasTheme(dark = false) { Box(Modifier.height(60.dp)) { TerminalPage(commands, "c", commands.panels["c"]!!) } }
        }
        compose.waitForIdle()
        fun find(view: View): TerminalKeyView? = view as? TerminalKeyView ?: (view as? ViewGroup)?.children?.firstNotNullOfOrNull(::find)
        val keys = find(root)!!
        assertTrue("${keys.width} x ${keys.height}", keys.width > 0 && keys.height > 0)
    }
}
