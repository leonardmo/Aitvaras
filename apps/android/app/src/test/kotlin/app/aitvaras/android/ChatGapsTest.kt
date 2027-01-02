package app.aitvaras.android

import android.content.ClipboardManager
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.contextmenu.data.TextContextMenuItem
import androidx.compose.foundation.text.contextmenu.data.TextContextMenuSession
import androidx.compose.foundation.text.contextmenu.provider.LocalTextContextMenuToolbarProvider
import androidx.compose.foundation.text.contextmenu.provider.TextContextMenuDataProvider
import androidx.compose.foundation.text.contextmenu.provider.TextContextMenuProvider
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.UsageReading
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.ErrorBar
import app.aitvaras.android.ui.ErrorNote
import app.aitvaras.android.ui.LocalErrorNote
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.chat.LimitWays
import app.aitvaras.android.ui.chat.MarkdownView
import app.aitvaras.android.ui.chat.MessageText
import app.aitvaras.android.ui.chat.NoteLines
import app.aitvaras.android.ui.chat.UsageBody
import app.aitvaras.android.ui.chat.doing
import app.aitvaras.android.ui.chat.fileDetail
import app.aitvaras.android.ui.chat.plainText
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Duration
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.AttachmentKind
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ColumnAlignment
import uniffi.aitvaras_viewmodels.ContextGauge
import uniffi.aitvaras_viewmodels.ListMarker
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.MdSpan
import uniffi.aitvaras_viewmodels.SpanKind
import uniffi.aitvaras_viewmodels.StopActions
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TurnAction
import uniffi.aitvaras_viewmodels.UsageLimitOptions

/** What the Mac's chat had and the phone's didn't (#534). */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w412dp-h1600dp-xhdpi")
class ChatGapsTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private fun span(text: String, kind: SpanKind = SpanKind.TEXT) = MdSpan(text, kind, false, false, false, null, null)
    private fun block(kind: MdBlockKind, depth: UInt = 0u, marker: ListMarker? = null) = MdBlock(0u, depth, marker, kind)
    private fun words(text: String) = MdBlockKind.Paragraph(listOf(span(text)))

    private val answer = listOf(
        block(MdBlockKind.Paragraph(listOf(span("Energy is "), span("E = mc^2", SpanKind.MATH)))),
        block(words("First"), 1u, ListMarker("1.", null)), block(words("Done"), 2u, ListMarker("•", true)),
        block(MdBlockKind.Table(listOf(ColumnAlignment.LEFT, ColumnAlignment.LEFT), listOf(listOf(span("A")), listOf(span("B"))), listOf(listOf(listOf(span("1")), listOf(span("2")))))),
        block(MdBlockKind.Rule), block(MdBlockKind.Math("\\frac{a}{b}")), block(MdBlockKind.Code("kotlin", "val x = 1\n", false)),
    )

    @Test
    fun anAnswerCopiesAsPlainText() {
        assertEquals("Energy is \$E = mc^2\$\n\n1. First\n  ☑ Done\n\nA\tB\n1\t2\n\n\$\$\\frac{a}{b}\$\$\n\nval x = 1", answer.plainText())
        assertEquals("", emptyList<MdBlock>().plainText())
    }

    /** The menu of a selection has the whole message too. */
    @Test
    fun aLongPressOffersToCopyTheMessage() {
        val menus = mutableListOf<TextContextMenuDataProvider>()
        val menu = object : TextContextMenuProvider {
            override suspend fun showTextContextMenu(dataProvider: TextContextMenuDataProvider) { menus += dataProvider }
        }
        compose.setContent {
            CompositionLocalProvider(LocalTextContextMenuToolbarProvider provides menu) {
                AitvarasTheme(dark = false) { MessageText({ answer.plainText() }) { MarkdownView(answer, T.Color.Text.primary()) } }
            }
        }
        compose.onNodeWithText("First").performTouchInput { longClick() }
        compose.waitForIdle()
        val item = compose.runOnIdle { menus.last().data().components.filterIsInstance<TextContextMenuItem>().single { it.label == "Copy message" } }
        var closed = false
        compose.runOnIdle { item.onClick(object : TextContextMenuSession { override fun close() { closed = true } }) }
        assertEquals(answer.plainText(), app.getSystemService(ClipboardManager::class.java).primaryClip!!.getItemAt(0).text)
        assertEquals(true, closed)
    }

    /** What stands drawn in the text with [words]: a selection takes the LaTeX instead. */
    private fun drawn(words: String): List<Rect> {
        val texts = mutableListOf<TextLayoutResult>()
        compose.onNodeWithText(words, substring = true).performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(texts) }
        return texts.single().placeholderRects.filterNotNull()
    }

    private fun math(text: String) = span(text, SpanKind.MATH)

    private fun show(blocks: List<MdBlock>, scale: Float = 1f, width: Dp = 372.dp) = compose.setContent {
        val density = LocalDensity.current
        CompositionLocalProvider(LocalDensity provides Density(density.density, scale)) {
            AitvarasTheme(dark = false) { Box(Modifier.width(width).testTag("answer")) { MarkdownView(blocks, T.Color.Text.primary()) } }
        }
    }

    @Test
    fun aFormulaIsDrawnOrShowsItsSource() {
        show(listOf(block(MdBlockKind.Math("\\frac{a}{b}")), block(MdBlockKind.Math("\\unknown{x}")), block(MdBlockKind.Paragraph(listOf(span("so "), math("x^2"), span(" and "), math("\\unknown{y}"))))))
        assertEquals(1, drawn("\$\$\\frac{a}{b}\$\$").size)
        assertEquals(0, drawn("\\unknown{x}").size)
        assertEquals(1, drawn("so \$x^2\$ and \\unknown{y}").size)
    }

    /** An answer is kept, so one that can't be laid out would close the app each time its chat opens. */
    @Test
    fun noFormulaClosesTheApp() {
        val wide = "\u2014".repeat(4_000)
        val large = "\\begin{matrix}" + "\u2014".repeat(550) + "\\\\a".repeat(385) + "\\end{matrix}"
        val texts = listOf("\\_\\_\\_", "\\_", "\\text{___}", "'", "\\,", ".", wide, large)
        show(texts.flatMap { tex ->
            listOf(
                block(MdBlockKind.Paragraph(listOf(span("a "), math(tex)))), block(MdBlockKind.Math(tex)), block(MdBlockKind.Heading(1u, listOf(math(tex)))),
                block(MdBlockKind.Table(listOf(ColumnAlignment.LEFT), listOf(listOf(math(tex))), listOf(listOf(listOf(math(tex)))))),
            )
        }, scale = 2f)
        compose.onNodeWithTag("answer").assertExists()
    }

    private val loss = "L = -\\sum_{i=1}^{n} y_i \\log(p_i)"

    /** Nothing is cut off, at any text size: a little too wide is drawn smaller, wider than that shows the source, which wraps. */
    @Test
    fun aWideFormulaStaysInsideTheLine() {
        var scale by mutableFloatStateOf(1f)
        var width by mutableStateOf(372.dp)
        compose.setContent {
            CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, scale)) {
                AitvarasTheme(dark = false) { Box(Modifier.width(width)) { MarkdownView(listOf(block(MdBlockKind.Paragraph(listOf(span("The loss is "), math(loss))))), T.Color.Text.primary()) } }
            }
        }
        val full = drawn("The loss").single().width
        val density = app.resources.displayMetrics.density
        for (share in listOf(0.95f, 0.85f)) {
            compose.runOnIdle { width = (full * share / density).dp }
            compose.waitForIdle()
            val now = drawn("The loss").single()
            assertTrue("$share", now.width <= full * share && now.right <= full * share + 1)
        }
        compose.runOnIdle { width = (full * 0.7f / density).dp }
        compose.waitForIdle()
        assertEquals(0, drawn("The loss").size)
        compose.runOnIdle { width = 372.dp; scale = 2f }
        compose.waitForIdle()
        for (rect in drawn("The loss")) assertTrue(rect.right <= 372 * density + 1)
    }

    /** A fraction in a sentence leaves the paragraph's lines as far apart as those around it. */
    @Test
    fun aFractionKeepsTheLinesApart() {
        fun height(words: String): Float {
            val texts = mutableListOf<TextLayoutResult>()
            compose.onNodeWithText(words, substring = true).performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(texts) }
            return texts.single().let { it.getLineBottom(1) - it.getLineTop(1) }
        }
        val words = " and words that fill two lines and more of them. ".repeat(3)
        show(listOf(block(words("Plain$words")), block(MdBlockKind.Paragraph(listOf(span("Drawn"), math("\\frac{dy}{dx}"), span(words))))))
        assertEquals(height("Plain"), height("Drawn"), 1f)
    }

    /** A matrix in a sentence covers no words above or below it. */
    @Test
    fun aHighFormulaMakesRoomInItsLine() {
        val words = "Some words that fill the lines above and below. "
        show(listOf(block(MdBlockKind.Paragraph(listOf(span(words.repeat(3)), math("\\begin{pmatrix} 1 \\\\ 2 \\\\ 3 \\end{pmatrix}"), span(" " + words.repeat(3)))))))
        val texts = mutableListOf<TextLayoutResult>()
        compose.onNodeWithText("Some words", substring = true).performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(texts) }
        val text = texts.single()
        val rect = text.placeholderRects.single()!!
        val line = text.getLineForVerticalPosition(rect.center.y)
        assertTrue("${rect.top} ${text.getLineTop(line)}", rect.top >= text.getLineTop(line) - 1)
        assertTrue("${rect.bottom} ${text.getLineBottom(line)}", rect.bottom <= text.getLineBottom(line) + 1)
    }

    /** composer.md, "Usage capsule": a screen reader says it, nothing shows it. */
    @Test
    fun thePaceIsOnlyRead() {
        val now = Instant.parse("2027-01-06T12:00:00Z")
        val ahead = UsageReading("5 hours", 80, now.plusSeconds(9_000), Duration.ofHours(5))
        compose.setContent { AitvarasTheme(dark = false) { Column { UsageBody(listOf(ahead), null, now) } } }
        compose.onNodeWithText("Ahead of pace", substring = true).assertDoesNotExist()
        compose.onNode(hasContentDescription("Ahead of pace", substring = true), useUnmergedTree = true).assertExists()
    }

    @Test
    fun theContextSaysWhatWasAddedAndCompacts() {
        var context by mutableStateOf(ContextGauge(50_000uL, 200_000uL, 12_000uL, canCompact = true, compactQueued = false))
        var asked = 0
        compose.setContent { AitvarasTheme(dark = false) { Column { UsageBody(emptyList<UsageReading>(), context, Instant.now()) { asked++ } } } }
        compose.onNodeWithText("Aitvaras added", substring = true).assertExists()
        compose.onNodeWithText("Compact Now").performClick()
        assertEquals(1, asked)
        compose.runOnIdle { context = context.copy(compactQueued = true) }
        compose.onNodeWithText("Compact Queued").assertIsNotEnabled()
        compose.runOnIdle { context = context.copy(canCompact = false, compactQueued = false) }
        compose.onNodeWithText("Compact Now").assertDoesNotExist()
    }

    /** From the first second, and then after every step. */
    @Test
    fun aLocalModelsFiguresAreThereFromTheStart() {
        var context by mutableStateOf(ContextGauge(0uL, 128_000uL, 0uL, canCompact = false, compactQueued = false))
        var local by mutableStateOf(true)
        compose.setContent { AitvarasTheme(dark = false) { Column { UsageBody(emptyList<UsageReading>(), context, Instant.now(), local) } } }
        compose.onNodeWithText("0 of 128k tokens", substring = true).assertExists()
        compose.onNodeWithText("Speed: not measured yet").assertExists()
        compose.runOnIdle { context = context.copy(usedTokens = 64_000uL, tokensPerSecond = 42u) }
        compose.onNodeWithText("64k of 128k tokens", substring = true).assertExists()
        compose.onNodeWithText("Last answer: 42 tokens per second").assertExists()
        // A model that isn't local has limits instead.
        compose.runOnIdle { context = context.copy(tokensPerSecond = null); local = false }
        compose.onNodeWithText("Speed", substring = true).assertDoesNotExist()
    }

    private fun limited(limit: UsageLimitOptions) = TranscriptLive(state = ChatState.STOPPED, queue = emptyList(), stop = StopActions(afterSeq = 7uL, reason = "Weekly limit reached", canRetry = false, usageLimit = limit), nextWakeupMs = null)

    @Test
    fun aUsageLimitOffersTheServerFirst() {
        val actions = mutableListOf<TurnAction>()
        var moved = 0
        var limit by mutableStateOf(UsageLimitOptions(autoContinue = true, continuesAtMs = 1uL, keepAwake = false, continueWith = listOf(ChatAgent.CODEX)))
        compose.setContent { AitvarasTheme(dark = false) { NoteLines(limited(limit), { actions += it }, LimitWays("Home server", "Mac") { moved++ }) {} } }
        compose.onNodeWithText("Move to Home server").performClick()
        compose.onNodeWithText("Keep Mac awake until then").performClick()
        compose.onNodeWithText("Continue then").performClick()
        assertEquals(1, moved)
        assertEquals(listOf(TurnAction.KeepAwake(true), TurnAction.AutoContinue(false)), actions)
        // Nothing to stay awake for, and without a time nothing can continue.
        compose.runOnIdle { limit = limit.copy(autoContinue = false, continuesAtMs = null) }
        compose.onNodeWithText("Keep Mac awake until then").assertIsNotEnabled()
        compose.onNodeWithText("Continue then").assertIsNotEnabled()
    }

    @Test
    fun aServerIsNotKeptAwake() {
        compose.setContent { AitvarasTheme(dark = false) { NoteLines(limited(UsageLimitOptions(true, 1uL, false, emptyList())), {}) {} } }
        compose.onNodeWithText("awake", substring = true).assertDoesNotExist()
        compose.onNodeWithText("Move to", substring = true).assertDoesNotExist()
    }

    @Test
    fun theHeaderSaysWhatTheTurnDoes() {
        fun row(state: ChatState) = ChatSummary(
            id = "c", projectId = "general", title = "Chat", glyph = "chat", archived = false, agentTitle = "", state = state, unseen = false, updatedMs = 1uL,
            mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
        )
        assertEquals("Working", row(ChatState.RUNNING).doing)
        assertEquals("Waiting for you", row(ChatState.NEEDS_YOU).doing)
        for (state in listOf(ChatState.SEEN, ChatState.FINISHED, ChatState.FAILED, ChatState.STOPPED, ChatState.MOVING)) assertNull(row(state).doing)
    }

    @Test
    fun aScaledPictureSaysSo() {
        val picture = AttachmentView("a", "photo.png", AttachmentKind.IMAGE, "image/png", 2_000_000uL, 4_000u, 3_000u, null, 1_568u, 1_176u)
        compose.setContent {
            AitvarasTheme(dark = false) {
                Column {
                    Text(fileDetail(picture))
                    Text(fileDetail(picture.copy(sentWidth = null, sentHeight = null)))
                }
            }
        }
        compose.onNodeWithText("sent scaled to 1568 × 1176", substring = true).assertExists()
        compose.onAllNodesWithText("PNG", substring = true).fetchSemanticsNodes().let { assertEquals(2, it.size) }
    }

    /** It blocks nothing, and a sheet or a dialog doesn't hide it. */
    @Test
    fun theErrorBarStaysUntilItIsDismissed() {
        var error by mutableStateOf<String?>("The server can't be reached.")
        var over by mutableStateOf("")
        var pressed = 0
        compose.setContent {
            AitvarasTheme(dark = false) {
                CompositionLocalProvider(LocalErrorNote provides error?.let { ErrorNote(it) { error = null } }) {
                    Column {
                        AitvarasButton("Behind") { pressed++ }
                        ErrorBar()
                    }
                    if (over == "sheet") Sheet("Sheet", {}) { Box {} }
                    if (over == "dialog") Ask("Dialog", {}, confirm = {}) { Text("Question") }
                }
            }
        }
        compose.onNodeWithText("Behind").performClick()
        assertEquals("the app goes on", 1, pressed)
        for (one in listOf("sheet", "dialog")) {
            compose.runOnIdle { over = one }
            assertEquals(one, 2, compose.onAllNodesWithText("The server can't be reached.").fetchSemanticsNodes().size)
        }
        compose.runOnIdle { over = "" }
        compose.onNodeWithText("Dismiss").performClick()
        compose.onNodeWithText("The server can't be reached.").assertDoesNotExist()
        assertNull(error)
    }
}
