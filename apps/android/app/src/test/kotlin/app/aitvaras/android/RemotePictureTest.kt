package app.aitvaras.android

import android.graphics.Bitmap
import android.net.ConnectivityManager
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertHasNoClickAction
import androidx.compose.ui.test.assertHeightIsEqualTo
import androidx.compose.ui.test.assertWidthIsEqualTo
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.PictureKey
import app.aitvaras.android.session.PictureOffer
import app.aitvaras.android.session.PictureState
import app.aitvaras.android.session.Pictures
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.chat.MAX_DECODED
import app.aitvaras.android.ui.chat.MarkdownView
import app.aitvaras.android.ui.chat.decode
import app.aitvaras.tokens.AitvarasTokens as T
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.ImageSource
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.MdSpan
import uniffi.aitvaras_viewmodels.SpanKind

/** Pictures of a chat on another device (transcript-and-cards.md, "Code and pictures"). */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class RemotePictureTest {
    @get:Rule
    val compose = createComposeRule()

    @get:Rule
    val folder = TemporaryFolder()

    private val pictures = Pictures(CoroutineScope(Dispatchers.Unconfined))
    private var asked = 0
    private var tapped = 0
    private var answer = CompletableDeferred<String>()
    private val opened = mutableListOf<String>()

    @Before
    fun setUp() = metered(false)

    private fun metered(on: Boolean) {
        val manager = RuntimeEnvironment.getApplication().getSystemService(ConnectivityManager::class.java)
        shadowOf(manager).setActiveNetworkInfo(
            org.robolectric.shadows.ShadowNetworkInfo.newInstance(
                android.net.NetworkInfo.DetailedState.CONNECTED,
                if (on) ConnectivityManager.TYPE_MOBILE else ConnectivityManager.TYPE_WIFI, 0, true, android.net.NetworkInfo.State.CONNECTED,
            ),
        )
        assertEquals(on, manager.isActiveNetworkMetered)
    }

    private fun source(small: Boolean = true, width: Int = 800, height: Int = 400) =
        ImageSource.Elsewhere("out/a.png", width.toUInt(), height.toUInt(), 3_200_000uL, "1", small)

    private fun offer(source: ImageSource.Elsewhere) = PictureOffer(pictures, PictureKey("c", 1uL, source), { tap ->
        asked++
        if (tap) tapped++
        answer.await()
    }) { opened += it }

    private fun show(source: ImageSource.Elsewhere, offered: Boolean = true) = compose.setContent {
        AitvarasTheme {
            Box(Modifier.width(200.dp)) {
                val below = MdBlock(0u, 0u, null, MdBlockKind.Paragraph(listOf(MdSpan("Below", SpanKind.TEXT, false, false, false, null, null))))
                MarkdownView(listOf(MdBlock(0u, 0u, null, MdBlockKind.Image("The chart", source, null)), below), Color.Black, picture = { if (offered) offer(it) else null })
            }
        }
    }

    private fun picture(width: Int = 40, height: Int = 20): String {
        val file = File(folder.root, "$width.png")
        file.outputStream().use { Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, it) }
        return file.path
    }

    private fun says(words: String) = compose.onNodeWithContentDescription(words)

    /** What comes after the picture never moves and is never under it. */
    private fun belowIsAt(height: Dp) =
        assertEquals((height + T.Chat.sizeTouch * T.ChatRatio.paragraphSpacing).value, compose.onNodeWithText("Below").getUnclippedBoundsInRoot().top.value, 1f)

    @Test
    fun aSmallOneLoadsItselfInItsRoomAndOpensOnATap() {
        show(source())
        says("The chart. Loading picture…").assertHasNoClickAction().assertWidthIsEqualTo(200.dp).assertHeightIsEqualTo(100.dp)
        belowIsAt(100.dp)
        val path = picture()
        answer.complete(path)
        compose.waitUntil(5_000) { pictures[PictureKey("c", 1uL, source())] == PictureState.Here(path) }
        belowIsAt(100.dp)
        says("The chart").assertWidthIsEqualTo(200.dp).assertHeightIsEqualTo(100.dp).performClick()
        compose.runOnIdle {
            assertEquals(1, asked)
            assertEquals(listOf(path), opened)
        }
    }

    @Test
    fun aLargeOneWaitsForATap() {
        show(source(small = false))
        says("The chart. Show Picture (3.2 MB)").assertHasClickAction()
        compose.runOnIdle { assertEquals(0, asked) }
        says("The chart. Show Picture (3.2 MB)").performClick()
        says("The chart. Loading picture…").assertExists()
        compose.runOnIdle { assertEquals(1, asked) }
    }

    @Test
    fun onAMeteredConnectionEveryPictureWaitsForATap() {
        metered(true)
        show(source())
        says("The chart. Show Picture (3.2 MB)").performClick()
        compose.runOnIdle { assertEquals(1, asked) }
    }

    @Test
    fun aFailureSaysWhyAndTriesAgain() {
        answer.completeExceptionally(CoreException.Unreachable("Home server can't be reached."))
        show(source())
        val failed = says("The chart. Home server can't be reached. Try Again")
        failed.assertExists()
        compose.runOnIdle {
            // Its row comes back on the screen: it still says so, and asks nobody.
            offer(source()).bring(asked = false)
            assertEquals(1 to 0, asked to tapped)
        }
        answer = CompletableDeferred(picture())
        failed.performClick()
        says("The chart").assertExists()
        compose.runOnIdle { assertEquals(2 to 1, asked to tapped) }
    }

    /** The cache made room for others: it can be brought again. */
    @Test
    fun aCopyThatIsGoneSaysSo() {
        answer.complete("/nonexistent/a.png")
        show(source())
        compose.waitUntil(5_000) { pictures[PictureKey("c", 1uL, source())] is PictureState.Failed }
        says("The chart. The picture couldn't be read. Try Again").assertHasClickAction()
    }

    @Test
    fun whileTheAnswerStreamsOnlyItsRoomIsThere() {
        show(source(), offered = false)
        says("The chart").assertHasNoClickAction().assertHeightIsEqualTo(100.dp)
        belowIsAt(100.dp)
        compose.runOnIdle { assertEquals(0, asked) }
    }

    @Test
    fun aPictureIsNeverLargerThanItIsNorTallerThanTheCap() {
        metered(true)
        show(source(width = 60, height = 30))
        says("The chart. Show Picture (3.2 MB)").assertWidthIsEqualTo(60.dp).assertHeightIsEqualTo(30.dp)
    }

    /** Only a broken device says that; the chat stays usable. */
    @Test
    fun aPictureWithoutASizeStillHasAPlace() {
        metered(true)
        val none = source(width = 0, height = 0)
        show(none)
        says("The chart. Show Picture (3.2 MB)").assertWidthIsEqualTo(1.dp).assertHeightIsEqualTo(1.dp)
    }

    @Test
    fun aTallOneStopsAtTheCap() {
        metered(true)
        show(source(width = 500, height = 4800))
        says("The chart. Show Picture (3.2 MB)").assertWidthIsEqualTo(50.dp).assertHeightIsEqualTo(480.dp)
        belowIsAt(480.dp)
    }

    @Test
    fun aLargePictureNeverDecodesAtFullSize() {
        val decoded = decode(picture(5000, 100))!!
        assertEquals(true, decoded.width in 1000..MAX_DECODED)
        File(folder.root, "text.png").writeText("a password")
        assertNull(decode(File(folder.root, "text.png").path))
    }
}
