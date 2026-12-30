package app.aitvaras.android

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertHasNoClickAction
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performTouchInput
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.chat.ChatName
import app.aitvaras.android.ui.chat.MarkdownView
import app.aitvaras.android.ui.chat.missingPicture
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ImageSource
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind

/** android.md, "Chat": the title renames the chat, the glyph opens its menu. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class ChatNameTest {
    @get:Rule val compose = createComposeRule()

    private fun show(content: @Composable () -> Unit) = compose.setContent { AitvarasTheme(dark = false) { Column { content() } } }

    private fun chat(title: String) = ChatSummary(
        id = title, projectId = "p", title = title, glyph = "chat", archived = false, agentTitle = "", state = ChatState.SEEN, unseen = false, updatedMs = 0uL,
        mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
    )

    private fun tapSays(label: String?) = SemanticsMatcher("a tap says $label") { it.config.getOrNull(SemanticsActions.OnClick)?.label == label }

    @Test fun theTitleRenamesAndTheGlyphOpensTheMenu() {
        var menus = 0
        var renames = 0
        show { Row { ChatName(chat("Garden plan"), "Mac", { menus++ }, { renames++ }) } }
        val title = compose.onNodeWithText("Garden plan")
        title.assert(tapSays("Rename chat"))
        title.performClick()
        compose.runOnIdle { assertEquals(1 to 0, renames to menus) }
        title.performTouchInput { longClick() }
        compose.onNodeWithContentDescription("Chat menu").performClick()
        compose.runOnIdle { assertEquals(1 to 2, renames to menus) }
    }

    /** Nothing in a copy can be changed, and a chat that moves still has its menu. */
    @Test fun aTitleThatCantBeRenamedDoesNotSaySo() {
        show {
            Row { ChatName(chat("A copy"), "Mac", null, null) }
            Row { ChatName(chat("On its way"), "Mac", {}, null) }
        }
        compose.onNodeWithText("A copy").assertHasNoClickAction()
        compose.onNodeWithText("On its way").assert(tapSays(null))
        compose.onAllNodesWithContentDescription("Chat menu").assertCountEquals(1)
    }

    @Test fun theKeyboardSavesANameUnlessItIsEmptyOrTheSame() {
        var round by mutableStateOf(0)
        var saved: String? = null
        var closed = false
        show { key(round) { TextDialog("Rename chat", "Garden", 120, needsText = true, close = { closed = true }) { saved = it } } }
        for ((typed, kept) in listOf(" Pond " to "Pond", "  " to null, "Garden" to null)) {
            compose.runOnIdle { round++; saved = null; closed = false }
            compose.waitForIdle()
            compose.onNode(hasSetTextAction()).performTextReplacement(typed)
            compose.onNode(hasSetTextAction()).performImeAction()
            compose.runOnIdle {
                assertEquals("'$typed'", kept, saved)
                assertEquals("an empty name stays open", typed.isNotBlank(), closed)
            }
        }
    }

    @Test fun theOldNameKeepsTheOneTheAgentGaveMeanwhile() {
        var title by mutableStateOf("Garden")
        var saved: String? = null
        show { TextDialog("Rename chat", title, 120, needsText = true, close = {}) { saved = it } }
        compose.runOnIdle { title = "Beds and paths" }
        compose.onNode(hasSetTextAction()).performImeAction()
        compose.runOnIdle { assertEquals(null, saved) }
    }

    @Test fun aMissingPictureSaysWhy() {
        val source = ImageSource.Unavailable("out/a.png", "isn't in this chat's folder")
        assertEquals("Image: The chart  out/a.png isn't in this chat's folder", missingPicture("The chart", source))
        assertEquals("Image  out/a.png isn't in this chat's folder", missingPicture("", source))
        // Also inside a link, as on the Mac.
        val badge = MdBlockKind.Image("The chart", source, "https://example.org")
        show { MarkdownView(listOf(MdBlock(0u, 0u, null, badge)), Color.Black) }
        compose.onNodeWithText("Image: The chart  out/a.png isn't in this chat's folder").assertExists()
    }
}
