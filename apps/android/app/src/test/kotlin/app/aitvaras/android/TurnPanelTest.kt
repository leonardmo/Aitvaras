package app.aitvaras.android

import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.PanelMemory
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.chat.RowActions
import app.aitvaras.android.ui.chat.TranscriptRowView
import app.aitvaras.android.ui.chat.TurnPanel
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.ActivityEntry
import uniffi.aitvaras_viewmodels.ActivityKind
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase

/** What the panel draws in its first frame. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class TurnPanelTest {
    @get:Rule
    val compose = createComposeRule()

    /** Through the row, as the chat shows it. */
    @Test
    fun aChatOpenedAgainKeepsItsPanelOpen() {
        val turn = TurnActivity(TurnPhase.WORKING, true, emptyList(), emptyList(), 0u, 0u, null, null, 0uL, null, 1uL)
        val row = TranscriptRow(1uL, TranscriptItem.User("Go", true, emptyList()), activity = turn)
        val actions = object : RowActions by FollowTest.None {
            override val panels = PanelMemory()
        }
        var visit by mutableStateOf(0)
        compose.setContent { AitvarasTheme(dark = false) { key(visit) { TranscriptRowView(row, { CardInputs() }, actions) } } }
        compose.onAllNodesWithText("History").assertCountEquals(0)
        actions.panels.opened(turn, true)
        visit = 1
        compose.onNodeWithText("History").assertExists()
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
