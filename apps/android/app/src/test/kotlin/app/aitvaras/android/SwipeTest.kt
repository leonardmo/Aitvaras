package app.aitvaras.android

import androidx.activity.BackEventCompat
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.TouchInjectionScope
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.dp
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.LocalSwipeStarts
import app.aitvaras.android.ui.Member
import app.aitvaras.android.ui.SwipeStarts
import app.aitvaras.android.ui.keepsSwipes
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.ColumnAlignment
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.Markdown
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.MdSpan
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.MirrorsPatch
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.QuestionView
import uniffi.aitvaras_viewmodels.SpanKind
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow

/** Swiping right in a chat, and everything else a finger can mean there (android.md, "Gestures"). */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w400dp-h800dp-xhdpi")
class SwipeTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>(Animations)

    /** Android's setting for them. */
    private object Animations : MotionDurationScale {
        override var scaleFactor = 1f
    }

    @After
    fun animationsBack() {
        Animations.scaleFactor = 1f
    }

    private val phone = SilentCore()
    private lateinit var session: Session

    private fun text(words: String) = MdBlockKind.Paragraph(listOf(MdSpan(words, SpanKind.TEXT, false, false, false, null, null)))
    private fun answer(vararg blocks: MdBlockKind) = TranscriptItem.Assistant(Markdown("", blocks.map { MdBlock(0u, 0u, null, it) }), false)

    private fun open(vararg items: TranscriptItem) {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES", "android.permission.POST_NOTIFICATIONS")
        session = Session(phone, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, nextStart = { _, _ -> null })
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "Mac", true, DeviceLink.ONLINE, null, false, null, true)))))
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(ProjectRow("p", "Garden", true, null, null, null, null, null)))))
        // Before its row arrived: the composer asks the real core about the agents of a chat it knows.
        reopen()
        val live = TranscriptLive(state = ChatState.SEEN, queue = emptyList(), stop = null, nextWakeupMs = null)
        phone.remote.transcripts["a"]!!.onPatches(listOf(TranscriptPatch.Reset(items.mapIndexed { at, item -> TranscriptRow((at + 1).toULong(), item) }, items.size.toULong(), 0uL, live, null)))
        compose.mainClock.autoAdvance = false
        compose.setContent { AitvarasTheme(dark = false) { Member(session) } }
        settle()
    }

    /** The whole app never becomes idle in a test, so the clock is moved by hand. */
    private fun settle() = compose.mainClock.advanceTimeBy(1_500)

    /** The next frame shows it. */
    private fun change(work: () -> Unit) = compose.runOnUiThread {
        work()
        Snapshot.sendApplyNotifications()
    }

    private fun reopen() = session.open(session.devices.first(), "a")

    /** Slowly enough that only the way counts. [by] and [down] in parts of the screen's width. */
    private fun TouchInjectionScope.drag(from: Offset, by: Float, down: Float = 0f, lift: Boolean = true) {
        val width = compose.onRoot().fetchSemanticsNode().size.width
        down(from)
        for (step in 1..20) moveTo(from + Offset(by * width * step / 20, down * width * step / 20), 50)
        if (lift) {
            advanceEventTime(300)
            move()
            up()
        }
    }

    private fun SemanticsNodeInteraction.swipe(by: Float = 0.6f, down: Float = 0f) {
        performTouchInput { drag(center, by, down) }
        settle()
    }

    private val page get() = compose.onNodeWithContentDescription("Find in chat").getUnclippedBoundsInRoot().left
    private fun stays(why: String) {
        assertNotNull(why, session.chat)
        compose.onNodeWithContentDescription("Find in chat").assertExists()
    }
    private fun left(why: String = "swiped back") {
        assertNull(why, session.chat)
        compose.onNodeWithContentDescription("Find in chat").assertDoesNotExist()
        compose.onNodeWithText("Garden").assertExists()
    }

    /** The chat would cover the page. */
    @Test
    fun theCogwheelOpensTheProjectsSettingsAndBackLeadsToTheChat() {
        open(answer(text("Done")))
        val row = ChatSummary(
            id = "a", projectId = "p", title = "Chat", glyph = "chat", archived = true, agentTitle = "Claude Code", state = ChatState.SEEN,
            unseen = false, updatedMs = 1uL, mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
        )
        change { phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(listOf(row)))) }
        fun settings() {
            settle()
            compose.onNodeWithContentDescription("Settings of Garden").performTouchInput { down(center); up() }
            settle()
            left("covered by the chat")
            assertEquals("p", session.projectActions.page)
        }
        settings()
        change { compose.activity.onBackPressedDispatcher.onBackPressed() }
        settle()
        stays("back from its settings")
        assertNull(session.projectActions.page)

        // Another way in has no chat to go back to, and neither has one that was deleted.
        change {
            session.closeChat()
            session.projectActions.open("p")
            session.projectActions.back()
        }
        settle()
        left("opened from the list")
        change { reopen() }
        settings()
        change {
            phone.remote.chats!!.onPatches(listOf(ChatsPatch.Reset(emptyList())))
            session.projectActions.back()
        }
        settle()
        assertNull("deleted meanwhile", session.chat)
        assertNull(session.projectActions.page)

        // Its device went away: the copy on this phone.
        change {
            phone.mirrors!!.onPatches(listOf(MirrorsPatch.Reset(listOf(MirroredChat(row, "mac", "Mac", null)))))
            reopen()
            session.projectActions.open("p", session.chat)
            phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("mac", "Mac", true, DeviceLink.OFFLINE, null, false, null, true)))))
            session.projectActions.back()
        }
        settle()
        stays("its copy")
        assertNull(session.chat!!.device)
    }

    @Test
    fun swipingRightShowsAllProjects() {
        open(answer(text("Done")))
        session.chat!!.draft = "half a sentence"
        compose.onNodeWithText("Done").swipe()
        left()
        assertEquals(Place.Chats, session.place)
        // What was typed is still there.
        change { reopen() }
        assertEquals("half a sentence", session.chat!!.draft)
    }

    @Test
    fun thePageFollowsTheFingerAndGoesBackWhenLetGoEarly() {
        open(answer(text("Done")))
        val rest = page
        compose.onRoot().performTouchInput { drag(Offset(width * 0.3f, height * 0.5f), 0.25f, lift = false) }
        settle()
        assertTrue("moved by ${page - rest}", page - rest in 55.dp..95.dp)
        compose.onRoot().performTouchInput { advanceEventTime(300); move(); up() }
        settle()
        stays("let go early")
        assertEquals(rest.value, page.value, 0.5f)
    }

    @Test
    fun withoutAnimationsItFollowsAndThenJumps() {
        Animations.scaleFactor = 0f
        open(answer(text("Done")))
        val rest = page
        fun drag(by: Float) = compose.onRoot().performTouchInput { drag(Offset(width * 0.2f, height * 0.5f), by, lift = false) }
        fun lift() {
            compose.onRoot().performTouchInput { advanceEventTime(300); move(); up() }
            repeat(4) { compose.mainClock.advanceTimeByFrame() }
        }
        drag(0.25f)
        settle()
        assertTrue("follows", page > rest + 50.dp)
        lift()
        stays("let go early")
        assertEquals("back at once", rest.value, page.value, 0.5f)
        drag(0.6f)
        lift()
        left("at once")
    }

    @Test
    fun aFlickCountsByItsDirection() {
        open(answer(text("Done")))
        compose.onRoot().performTouchInput {
            down(center)
            moveBy(Offset(width * 0.4f, 0f), 200)
            repeat(4) { moveBy(Offset(-width * 0.05f, 0f), 16) }
            up()
        }
        settle()
        stays("on its way back to the left")
        compose.onRoot().performTouchInput {
            down(center)
            repeat(5) { moveBy(Offset(width * 0.05f, 0f), 16) }
            up()
        }
        settle()
        left("a flick")
    }

    /** Too few movements to tell its speed from the swipe alone: the way there counts too. */
    @Test
    fun aShortFlickLeavesAChatAtRest() {
        open(answer(text("Done")))
        compose.onRoot().performTouchInput {
            down(center)
            moveBy(Offset(width * 0.06f, 0f), 8)
            moveBy(Offset(width * 0.15f, 0f), 8)
            up()
        }
        settle()
        left("a short flick")
    }

    @Test
    fun whatScrollsSidewaysKeepsItsSwipes() {
        val long = "val answer = " + "x".repeat(200)
        val cell = "a name that takes much more than one line of a phone has room for, all of it in one cell"
        fun span(text: String) = listOf(MdSpan(text, SpanKind.TEXT, false, false, false, null, null))
        val table = MdBlockKind.Table(List(6) { ColumnAlignment.LEFT }, List(6) { span("Head $it") }, listOf(List(6) { span("$cell $it") }))
        open(answer(MdBlockKind.Code(null, long, false, false), table))
        for (wide in listOf(long, "Head 0")) {
            fun start() = compose.onNodeWithText(wide).getUnclippedBoundsInRoot().left
            val rest = start()
            fun swipe(by: Float) {
                val row = compose.onNodeWithText(wide).fetchSemanticsNode().boundsInRoot.center.y
                compose.onRoot().performTouchInput { drag(Offset(if (by > 0) width * 0.3f else width * 0.8f, row), by) }
                settle()
            }
            swipe(0.6f)
            stays("already at its start: $wide")
            swipe(-0.6f)
            assertTrue("scrolled", start() < rest - 100.dp)
            swipe(0.3f)
            stays("scrolls back: $wide")
            assertTrue("scrolled back", start() > rest - 200.dp)
        }
    }

    @Test
    fun codeThatFitsHasNothingToScroll() {
        open(answer(MdBlockKind.Code(null, "make check", false, false)))
        compose.onNodeWithText("make check").swipe()
        left("on short code")
    }

    @Test
    fun upAndDownWinsOverSideways() {
        open(*Array(60) { answer(text("row $it")) })
        compose.onRoot().performTouchInput { drag(Offset(width * 0.2f, height * 0.3f), 0.5f, 0.6f) }
        settle()
        stays("a slanted scroll")
        assertEquals("nor did it move", true, page > 300.dp)
    }

    @Test
    fun aLongPressSelectsText() {
        open(answer(text("Some words to select here")))
        compose.onNodeWithText("Some words to select here").performTouchInput {
            down(centerLeft + Offset(20f, 0f))
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            repeat(20) { moveBy(Offset(30f, 0f), 30) }
            up()
        }
        settle()
        stays("selected")
    }

    @Test
    fun textFieldsAndTheDockKeepTheirDrags() {
        open(TranscriptItem.Questions("q", listOf(QuestionView("q", "Which color?", emptyList(), false, true)), false, true))
        compose.onNodeWithContentDescription("Your own answer").swipe()
        stays("in a card's field")
        val low = compose.onNodeWithContentDescription("Send").fetchSemanticsNode().boundsInRoot
        for (y in listOf(low.top + 4, low.center.y, low.bottom - 4)) for (x in listOf(0.1f, 0.3f, 0.5f)) {
            compose.onRoot().performTouchInput { drag(Offset(width * x, y), 0.45f) }
            settle()
            stays("on the dock at $x, $y")
        }
    }

    @Test
    fun aSwipeNeverAnswersACard() {
        open(TranscriptItem.Plan("plan", Markdown("", listOf(MdBlock(0u, 0u, null, text("Dig, then sow")))), false, true))
        // SilentRemote would throw on an answer.
        compose.onNodeWithText("Keep planning").swipe()
        left("on a button")
        assertNull(session.lastError)
    }

    @Test
    fun aListThatStillRunsIsStoppedNotLeft() {
        open(*Array(60) { answer(text("row $it")) })
        compose.onRoot().performTouchInput {
            down(center)
            repeat(5) { moveBy(Offset(0f, 80f), 16) }
            up()
        }
        compose.mainClock.advanceTimeBy(50)
        compose.onRoot().performTouchInput { drag(center, 0.2f, 0.3f) }
        settle()
        stays("caught while it ran")
    }

    @Test
    fun theEdgeBelongsToAndroid() {
        open(answer(text("Done")))
        compose.runOnUiThread {
            val insets = WindowInsetsCompat.Builder().setInsets(WindowInsetsCompat.Type.systemGestures(), Insets.of(80, 0, 80, 0)).build()
            ViewCompat.dispatchApplyWindowInsets(compose.activity.window.decorView, insets)
        }
        settle()
        compose.onRoot().performTouchInput { drag(Offset(40f, height * 0.5f), 0.7f) }
        settle()
        stays("inside the zone")
        compose.onRoot().performTouchInput { drag(Offset(100f, height * 0.5f), 0.7f) }
        settle()
        left("beside it")
    }

    @Test
    fun aFingerAndroidTakesOverPutsTheChatBack() {
        open(answer(text("Done")))
        val rest = page
        compose.onRoot().performTouchInput { drag(Offset(width * 0.2f, height * 0.5f), 0.6f, lift = false) }
        compose.onRoot().performTouchInput { cancel() }
        settle()
        stays("canceled")
        assertEquals(rest.value, page.value, 0.5f)
    }

    @Test
    fun theBackGestureWorksAsBefore() {
        open(answer(text("Done")))
        val rest = page
        val back = compose.activity.onBackPressedDispatcher
        fun event(x: Float) = BackEventCompat(x, 800f, x / 800f, BackEventCompat.EDGE_LEFT)
        compose.runOnUiThread { back.dispatchOnBackStarted(event(0f)); back.dispatchOnBackProgressed(event(400f)) }
        settle()
        assertTrue("follows", page > rest + 150.dp)
        compose.runOnUiThread { back.dispatchOnBackCancelled() }
        settle()
        stays("canceled")
        assertEquals(rest.value, page.value, 0.5f)
        compose.runOnUiThread { back.dispatchOnBackStarted(event(0f)); back.dispatchOnBackProgressed(event(400f)); back.onBackPressed() }
        settle()
        left("back")
    }

    @Test
    fun aHeldBackButtonHasNoFinger() {
        open(answer(text("Done")))
        val rest = page
        val back = compose.activity.onBackPressedDispatcher
        fun event(progress: Float) = BackEventCompat(Float.NaN, Float.NaN, progress, BackEventCompat.EDGE_LEFT)
        compose.runOnUiThread { back.dispatchOnBackStarted(event(0f)); back.dispatchOnBackProgressed(event(0.5f)) }
        settle()
        assertTrue("follows", page > rest + 150.dp)
        compose.runOnUiThread { back.onBackPressed() }
        settle()
        left("back")
    }

    @Test
    fun aChatCaughtWhileItComesInLeavesNoBarBehind() {
        open(answer(text("Done")))
        change { session.closeChat() }
        settle()
        change { reopen() }
        compose.mainClock.advanceTimeBy(96)
        // The movement that makes it a swipe and the lift arrive together, while the chat still moves by itself.
        compose.onRoot().performTouchInput {
            down(center)
            moveBy(Offset(width * 0.06f, 0f), 8)
            moveBy(Offset(width * 0.3f, 0f), 8)
            up()
        }
        settle()
        left("a flick")
        change { reopen() }
        settle()
        compose.onNodeWithContentDescription("Memory").assertDoesNotExist()
    }

    @Test
    fun aChatThatGoesAwayUnderTheFingerIsGone() {
        open(answer(text("Done")))
        compose.onRoot().performTouchInput { drag(Offset(width * 0.2f, height * 0.5f), 0.5f, lift = false) }
        change { session.closeChat() }
        compose.onRoot().performTouchInput { moveBy(Offset(20f, 0f)); up() }
        settle()
        left("closed meanwhile")
    }

    /** Its device came back, or it moved: the session opens it anew. */
    @Test
    fun aChatReplacedUnderTheFingerHasItsComposer() {
        open(answer(text("Done")))
        val send = compose.onNodeWithContentDescription("Send").getUnclippedBoundsInRoot()
        val back = compose.activity.onBackPressedDispatcher
        fun event(x: Float) = BackEventCompat(x, 800f, x / 800f, BackEventCompat.EDGE_LEFT)
        fun swipe() { compose.onRoot().performTouchInput { drag(Offset(width * 0.2f, height * 0.5f), 0.5f, lift = false) } }
        fun gesture() = compose.runOnUiThread { back.dispatchOnBackStarted(event(0f)); back.dispatchOnBackProgressed(event(400f)) }
        val ways = listOf<Triple<String, () -> Unit, () -> Unit>>(
            Triple("swipe", { swipe() }) { compose.onRoot().performTouchInput { up() }; Unit },
            Triple("back, canceled", { gesture() }) { compose.runOnUiThread { back.dispatchOnBackCancelled() } },
            Triple("back", { gesture() }) { compose.runOnUiThread { back.onBackPressed() } },
        )
        for ((at, way) in ways.withIndex()) {
            way.second()
            compose.mainClock.advanceTimeBy(100)
            change { session.open(session.devices.first(), "other $at") }
            compose.mainClock.advanceTimeByFrame()
            way.third()
            settle()
            stays(way.first)
            assertEquals(way.first, "other $at", session.chat?.id)
            compose.onNodeWithContentDescription("Memory").assertDoesNotExist()
            assertEquals(way.first, send, compose.onNodeWithContentDescription("Send").getUnclippedBoundsInRoot())
        }
    }

    /** Each window counts its fingers anew, so one of a dialog must not be taken for a later one in the chat. */
    @Test
    fun aFieldKeepsOnlyTheFingerThatIsOnIt() {
        val starts = SwipeStarts()
        compose.setContent { CompositionLocalProvider(LocalSwipeStarts provides starts) { Box(Modifier.size(80.dp).keepsSwipes()) } }
        compose.onRoot().performTouchInput { down(Offset(20f, 20f)) }
        compose.runOnIdle { assertNotNull(starts.kept) }
        compose.onRoot().performTouchInput { up() }
        compose.runOnIdle { assertNull(starts.kept) }
    }

    @Test
    fun aSwipeAlsoLeavesWhileFinding() {
        open(answer(text("Done")))
        change { session.chat!!.find() }
        settle()
        compose.onNodeWithText("Done").swipe()
        assertNull(session.chat)
    }
}
