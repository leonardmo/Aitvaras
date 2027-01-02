package app.aitvaras.android

import uniffi.aitvaras_viewmodels.ReviewView
import uniffi.aitvaras_viewmodels.ReviewState
import uniffi.aitvaras_viewmodels.ReviewOffer
import app.aitvaras.android.ui.chat.BelowAnswer
import androidx.compose.ui.test.onAllNodesWithContentDescription
import android.content.ClipboardManager
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.PanelMemory
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.chat.RowActions
import app.aitvaras.android.ui.chat.Rows
import app.aitvaras.android.ui.chat.TranscriptRowView
import app.aitvaras.android.ui.chat.TurnPanel
import app.aitvaras.android.ui.chat.TurnSummary
import java.io.File
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.ActivityEntry
import uniffi.aitvaras_viewmodels.ActivityKind
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.Markdown
import uniffi.aitvaras_viewmodels.MarkerTone
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.ProposalAnswer
import uniffi.aitvaras_viewmodels.ProposalChangeView
import uniffi.aitvaras_viewmodels.ProposalLineView
import uniffi.aitvaras_viewmodels.StuckKind
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase
import uniffi.aitvaras_viewmodels.TurnStuck

/** What the panel draws in its first frame. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class TurnPanelTest {
    @get:Rule
    val compose = createComposeRule()

    /** Through the list, as the chat shows it. */
    @Test
    fun aChatOpenedAgainKeepsItsPanelOpen() {
        val turn = TurnActivity(TurnPhase.WORKING, true, emptyList(), emptyList(), 0u, 0u, null, null, 0uL, null, 1uL)
        val row = TranscriptRow(1uL, TranscriptItem.User("Go", true, emptyList()), activity = turn)
        val transcript = Transcript { }
        transcript.apply(listOf(TranscriptPatch.Reset(listOf(row), 1uL, 0uL, TranscriptLive(state = ChatState.RUNNING, queue = emptyList(), stop = null, nextWakeupMs = null), null)))
        val actions = object : RowActions by FollowTest.None {
            override val panels = PanelMemory()
        }
        var visit by mutableStateOf(0)
        compose.setContent { AitvarasTheme(dark = false) { key(visit) { Rows(transcript, null, { CardInputs() }, actions) } } }
        compose.onAllNodesWithText("Tool calls land here").assertCountEquals(0)
        actions.panels.opened(turn, true)
        visit = 1
        compose.onNodeWithText("Tool calls land here").assertExists()
    }

    /** activity-panel.md, "Details" and "Place". */
    @Test
    fun detailsShowTheTurnsRowsAboveItsAnswerAndItsBox() {
        val turn = TurnActivity(TurnPhase.FINISHED, true, emptyList(), emptyList(), 1u, 0u, "Watered.", null, 1uL, 7_001uL, 0uL, first = 1uL, below = 3uL)
        val transcript = Transcript { }
        fun marker(seq: Int, text: String, details: Boolean = false) = TranscriptRow(seq.toULong(), TranscriptItem.Marker(text, MarkerTone.INFO), details = details)
        val rows = listOf(TranscriptRow(1uL, TranscriptItem.User("Go", true, emptyList()), activity = turn), marker(2, "the call", details = true), marker(3, "the answer"))
        transcript.apply(listOf(TranscriptPatch.Reset(rows, 3uL, 0uL, TranscriptLive(state = ChatState.FINISHED, queue = emptyList(), stop = null, nextWakeupMs = null), null)))
        compose.setContent { AitvarasTheme(dark = false) { Rows(transcript, null, { CardInputs() }, FollowTest.None) } }
        compose.onAllNodesWithText("the call").assertCountEquals(0)
        compose.onNodeWithText("Watered.").assertExists()
        compose.onNodeWithText("Details").performClick()
        fun top(text: String) = compose.onNodeWithText(text).fetchSemanticsNode().positionInRoot.y
        assertTrue("the box is last", top("Go") < top("the call") && top("the call") < top("the answer") && top("the answer") < top("Watered."))
        compose.onNodeWithText("Details").performClick()
        compose.onAllNodesWithText("the call").assertCountEquals(0)
    }

    /** chat.md, "Review with fresh eyes" and "Suggested next messages". */
    @Test
    fun theChatEndsWithTheReviewAndTheSuggestions() {
        fun turn(first: Int) = TurnActivity(TurnPhase.FINISHED, true, emptyList(), emptyList(), 1u, 0u, "Done $first.", null, 1uL, 7_001uL, 0uL, first = first.toULong(), below = (first + 1).toULong())
        val transcript = Transcript { }
        fun asked(seq: Int) = TranscriptRow(seq.toULong(), TranscriptItem.User("Ask $seq", true, emptyList()), activity = turn(seq))
        fun said(seq: Int) = TranscriptRow(seq.toULong(), TranscriptItem.Marker("the answer $seq", MarkerTone.INFO))
        fun show(blocked: String?) = transcript.apply(
            listOf(
                TranscriptPatch.Reset(
                    listOf(asked(1), said(2), asked(3), said(4)), 4uL, 0uL,
                    TranscriptLive(state = ChatState.FINISHED, queue = emptyList(), stop = null, nextWakeupMs = null, reviewOffer = ReviewOffer(blocked)), null,
                ),
            ),
        )
        show(null)
        var started = 0
        val actions = object : RowActions by FollowTest.None {
            override val startReview = { started += 1 }
        }
        var written by mutableStateOf("")
        var sending by mutableStateOf(false)
        val below = BelowAnswer(listOf("Run them on the phone"), ReviewView("r", ReviewState.CLEAN, "Nothing to fix"), { written }, sending = { sending }, take = { written = it })
        compose.setContent { AitvarasTheme(dark = false) { Rows(transcript, null, { CardInputs() }, actions, below = below) } }
        // Only the last answer's box has it.
        compose.onNodeWithText("Review").performClick()
        assertEquals(1, started)
        fun top(text: String) = compose.onNodeWithText(text).fetchSemanticsNode().positionInRoot.y
        val suggestion = compose.onNodeWithContentDescription("Suggested message: Run them on the phone")
        assertTrue("below the box", top("Done 3.") < suggestion.fetchSemanticsNode().positionInRoot.y)
        assertTrue("the card is last", suggestion.fetchSemanticsNode().positionInRoot.y < top("Nothing to fix"))
        val card = top("Nothing to fix")
        suggestion.performClick()
        assertEquals("into the message box, not sent", "Run them on the phone", written)
        compose.onAllNodesWithContentDescription("Suggested message: Run them on the phone").assertCountEquals(0)
        assertEquals("nothing moves", card, top("Nothing to fix"))
        written = ""
        compose.onNodeWithContentDescription("Suggested message: Run them on the phone").assertExists()
        // Sent: the box is empty before the chat shows the message.
        sending = true
        compose.waitForIdle()
        sending = false
        compose.waitForIdle()
        compose.onAllNodesWithContentDescription("Suggested message: Run them on the phone").assertCountEquals(0)
        show("Only local models can review this chat")
        compose.onAllNodesWithText("Only local models can review this chat").assertCountEquals(0)
        compose.onNodeWithContentDescription("Review").performClick()
        compose.onNodeWithText("Only local models can review this chat").assertExists()
        assertEquals("greyed, it starts none", 1, started)
    }

    /** The box is below a long answer, the details are above it. */
    @Test
    fun detailsThatOpenOutOfSightAreScrolledTo() {
        val turn = TurnActivity(TurnPhase.FINISHED, true, emptyList(), emptyList(), 1u, 0u, "Watered.", null, 1uL, 7_001uL, 0uL, first = 1uL, below = 5uL)
        val transcript = Transcript { }
        fun line(seq: Int, text: String, details: Boolean) = TranscriptRow(seq.toULong(), TranscriptItem.Marker(text, MarkerTone.INFO), details = details)
        val rows = listOf(
            TranscriptRow(1uL, TranscriptItem.User("Go", true, emptyList()), activity = turn), line(2, "the first call", true), line(3, "the last call", true),
            line(4, (1..120).joinToString("\n") { "line $it" }, false),
            // A memory saved after the answer is right above the box.
            line(5, "a saved memory", true),
        )
        transcript.apply(listOf(TranscriptPatch.Reset(rows, 5uL, 0uL, TranscriptLive(state = ChatState.FINISHED, queue = emptyList(), stop = null, nextWakeupMs = null), null)))
        compose.setContent { AitvarasTheme(dark = false) { Rows(transcript, null, { CardInputs() }, FollowTest.None) } }
        compose.onNodeWithText("Details").performClick()
        compose.waitForIdle()
        fun top(text: String) = compose.onNodeWithText(text).fetchSemanticsNode().positionInRoot.y
        assertTrue("the first one is at the top, the next below it", top("the first call") < 120f && top("the first call") < top("the last call"))
    }

    /** activity-panel.md, "Details": a no can always be taken back. */
    @Test
    fun aProposalTurnedDownKeepsAllowAgain() {
        val allowed = mutableListOf<Pair<String, UInt>>()
        val actions = object : RowActions by FollowTest.None {
            override val allowProposalAgain: ((String, UInt) -> Unit)? = { id, revision -> allowed += id to revision }
        }
        fun line(answer: ProposalAnswer, turnedDown: Boolean = true, mayRepeat: Boolean = false, refused: Boolean = false) = TranscriptRow(1uL, TranscriptItem.Tool(
            "aitvaras_propose_configuration", "", ToolRowState.SUCCEEDED, null, "", false, emptyList(),
            proposal = ProposalLineView("p", 2u, answer, mayRepeat, listOf(ProposalChangeView("Language", "English", "German", null, null)), turnedDown, refused),
        ))
        var row by mutableStateOf(line(ProposalAnswer.REJECTED))
        compose.setContent { AitvarasTheme(dark = false) { TranscriptRowView(row, { CardInputs() }, actions) } }
        for ((shown, words) in listOf(
            line(ProposalAnswer.REJECTED) to "You declined: Language",
            line(ProposalAnswer.APPROVED) to "You declined a part: Language",
            line(ProposalAnswer.REJECTED, refused = true) to "You rejected this earlier in this chat: Language",
        )) {
            row = shown
            compose.onNodeWithText(words).assertExists()
            compose.onNodeWithText("Allow Again").performClick()
        }
        assertEquals(List(3) { "p" to 2u }, allowed)
        row = line(ProposalAnswer.REJECTED, mayRepeat = true)
        compose.onNodeWithText("The agent can propose this again.").assertExists()
        compose.onAllNodesWithText("Allow Again").assertCountEquals(0)
        // Proposed again since: a detail like the rest.
        row = line(ProposalAnswer.REJECTED, turnedDown = false, mayRepeat = true)
        compose.onAllNodesWithText("The agent can propose this again.").assertCountEquals(0)
    }

    /** design/turns.json, "proposalLines": whose no it was, and that only the user takes it back. */
    @Test
    fun aProposalsLineSaysTheSameAsOnTheMac() {
        val cases = JSONObject(File(System.getProperty("aitvaras.turns")!!).readText()).getJSONArray("proposalLines")
        val lines = List(cases.length()) { cases.getJSONObject(it) }
        assertTrue(lines.isNotEmpty())
        val actions = object : RowActions by FollowTest.None {
            override val allowProposalAgain: ((String, UInt) -> Unit)? = { _, _ -> }
        }
        fun row(case: JSONObject) = TranscriptRow(1uL, TranscriptItem.Tool(
            "aitvaras_propose_configuration", "", ToolRowState.SUCCEEDED, null, "", false, emptyList(),
            proposal = ProposalLineView(
                "p", 1u, ProposalAnswer.valueOf(case.getString("answer").uppercase()), case.optBoolean("mayRepeat"),
                listOf(ProposalChangeView("Language", "English", "German", null, null)),
                case.optBoolean("turnedDown"), case.optBoolean("refused"), case.optBoolean("byParent"),
            ),
        ))
        var shown by mutableStateOf(row(lines[0]))
        compose.setContent { AitvarasTheme(dark = false) { TranscriptRowView(shown, { CardInputs() }, actions) } }
        for (case in lines) {
            shown = row(case)
            compose.onNodeWithText(case.getString("line")).assertExists(case.getString("name"))
            compose.onAllNodesWithText("Allow Again").assertCountEquals(if (case.getBoolean("allowAgain")) 1 else 0)
        }
    }

    /** activity-panel.md, "Details": no button where there is nothing to list. */
    @Test
    fun aTurnWithNothingToListHasNoDetails() {
        val turn = TurnActivity(TurnPhase.FINISHED, true, emptyList(), emptyList(), 1u, 0u, null, null, 1uL, 7_001uL, 0uL, first = 1uL, below = 2uL)
        var shown by mutableStateOf(turn)
        compose.setContent { AitvarasTheme(dark = false) { TurnSummary(shown, false, {}) } }
        compose.onNodeWithText("Details").assertExists()
        shown = turn.copy(hasDetails = false)
        compose.onAllNodesWithText("Details").assertCountEquals(0)
    }

    /** The pill still lies behind the open panel: a tap goes to what is seen. */
    @Test
    fun anOpenPanelClosesAtItsHead() {
        val turn = TurnActivity(TurnPhase.WORKING, true, emptyList(), emptyList(), 0u, 0u, null, null, 0uL, null, 1uL)
        compose.setContent { AitvarasTheme(dark = false) { TurnPanel(turn, Modifier.testTag("turn"), starts = true, memory = PanelMemory()) } }
        for (part in listOf(0.2f, 0.5f, 0.95f)) {
            compose.onNodeWithText("Tool calls land here").assertExists()
            compose.onNodeWithTag("turn").performTouchInput { click(Offset(width * part, 20.dp.toPx())) }
            compose.onAllNodesWithText("Tool calls land here").assertCountEquals(0)
            compose.onNodeWithTag("turn").performTouchInput { click(Offset(width * 0.3f, 20.dp.toPx())) }
        }
    }

    /** A long output shows its end, and all of it when asked or when Find is at it. */
    @Test
    fun aLongOutputOpens() {
        val row = TranscriptRow(1uL, TranscriptItem.Command("make", (1..30).joinToString("\n") { "line $it" }))
        var found by mutableStateOf(false)
        compose.setContent { AitvarasTheme(dark = false) { TranscriptRowView(row, { CardInputs() }, FollowTest.None, found) } }
        fun shown(line: String) = compose.onAllNodesWithText("$line\n", substring = true).fetchSemanticsNodes().size
        assertEquals(0, shown("line 2"))
        compose.onNodeWithText("Show all").performClick()
        assertEquals(1, shown("line 2"))
        compose.onNodeWithText("Show less").performClick()
        assertEquals(0, shown("line 2"))
        found = true
        compose.waitForIdle()
        assertEquals(1, shown("line 2"))
    }

    /** Also of more lines than can be laid out: how it ended counts. */
    @Test
    fun aVeryLongOutputKeepsItsEnd() {
        val row = TranscriptRow(1uL, TranscriptItem.Command("make", (1..5_000).joinToString("\n")))
        compose.setContent { AitvarasTheme(dark = false) { TranscriptRowView(row, { CardInputs() }, FollowTest.None) } }
        compose.onNodeWithText("4999\n5000", substring = true).assertExists()
        compose.onNodeWithText("Show all").performClick()
        compose.onNodeWithText("4999\n5000", substring = true).assertExists()
    }

    /** transcript-and-cards.md, "Code and pictures". */
    @Test
    fun codeOfAnAnswerCanBeCopied() {
        val code = "let a = 1\nlet b = 2"
        val answer = Markdown("", listOf(MdBlock(0u, 0u, null, MdBlockKind.Code("rust", code, false, false))))
        compose.setContent { AitvarasTheme(dark = false) { TranscriptRowView(TranscriptRow(1uL, TranscriptItem.Assistant(answer, false)), { CardInputs() }, FollowTest.None) } }
        compose.onNodeWithText("rust").assertExists()
        compose.onNodeWithText("Copy").performClick()
        val clipboard = RuntimeEnvironment.getApplication().getSystemService(ClipboardManager::class.java)
        assertEquals(code, clipboard.primaryClip!!.getItemAt(0).text.toString())
        compose.onNodeWithText("Copied").assertExists()
    }

    /** Only silence can be ended here, and only where the chat runs. */
    @Test
    fun aSilentTurnOffersToStopAndContinue() {
        fun turn(kind: StuckKind) =
            TurnActivity(TurnPhase.WORKING, false, emptyList(), emptyList(), 0u, 0u, null, null, 1uL, null, 0uL, stuck = TurnStuck(kind, System.currentTimeMillis().toULong(), null))
        var stops = 0
        var kind by mutableStateOf(StuckKind.entries.first { it != StuckKind.SILENT })
        var live by mutableStateOf(true)
        compose.mainClock.autoAdvance = false
        compose.setContent { AitvarasTheme(dark = false) { TurnPanel(turn(kind), stop = if (live) ({ stops++; Unit }) else null) } }
        compose.onAllNodesWithText("Stop and continue").assertCountEquals(0)
        kind = StuckKind.SILENT
        compose.mainClock.advanceTimeBy(100)
        compose.onNodeWithText("Stop and continue").performClick()
        assertTrue("$stops", stops == 1)
        live = false
        compose.mainClock.advanceTimeBy(100)
        compose.onAllNodesWithText("Stop and continue").assertCountEquals(0)
    }

    /** activity-panel.md, "Once, and only while it is watched". */
    @Test
    fun aPanelThatComesBackHasItsBubblesAtOnce() {
        val call = ActivityEntry(1uL, null, ActivityKind.TERMINAL, "Bash", "make", emptyList(), ToolRowState.SUCCEEDED, "")
        compose.mainClock.autoAdvance = false
        compose.setContent {
            AitvarasTheme(dark = false) {
                Box(Modifier.testTag("panel")) {
                    TurnPanel(TurnActivity(TurnPhase.WORKING, true, emptyList(), listOf(call), 1u, 0u, null, null, 0uL, null, 0uL), starts = true)
                }
            }
        }
        val image = compose.onNodeWithContentDescription("Terminal: make").captureToImage().asAndroidBitmap()
        val dark = (0 until image.width).sumOf { x -> (0 until image.height).count { y -> android.graphics.Color.luminance(image.getPixel(x, y)) < 0.1f } }
        assertTrue("$dark of ${image.width * image.height} are the terminal's ground", dark > image.width * image.height / 2)
    }
}
