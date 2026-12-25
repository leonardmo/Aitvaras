package app.aitvaras.android

import androidx.compose.foundation.layout.Box
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import app.aitvaras.android.ui.AitvarasTheme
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
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase

/** What the panel draws in its first frame. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class TurnPanelTest {
    @get:Rule
    val compose = createComposeRule()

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
