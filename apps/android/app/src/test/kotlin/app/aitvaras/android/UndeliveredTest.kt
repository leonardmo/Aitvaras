package app.aitvaras.android

import android.Manifest
import android.app.NotificationManager
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.activity.UndeliveredGroup
import app.aitvaras.android.ui.chat.question
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.NotificationRequest
import uniffi.aitvaras_viewmodels.ProposalChangeView
import uniffi.aitvaras_viewmodels.ProposalSkillView
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.UndeliveredRow

@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class UndeliveredTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    @Test
    fun aMessageShowsWhyItDidNotArriveAndGoesOnlyWithDelete() {
        val why = "For “Garden” on Server: the chat was deleted or moved"
        val deleted = mutableListOf<String>()
        compose.setContent {
            AitvarasTheme { UndeliveredGroup(listOf(UndeliveredRow("a", "Plant the tomatoes", why, 1u, 1L), UndeliveredRow("b", "", why, 2u, 1L))) { deleted += it } }
        }
        compose.onNodeWithText("Plant the tomatoes\n1 file").assertIsDisplayed()
        compose.onNodeWithText("2 files").assertIsDisplayed()
        // Only a text can be copied.
        compose.onNodeWithText("Copy").assertIsDisplayed()
        assertTrue(deleted.isEmpty())
        compose.onAllNodesWithText("Delete")[1].performClick()
        assertEquals(listOf("b"), deleted)
    }

    @Test
    fun itsNotificationLeadsToActivity() {
        val app = compose.activity.application
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        PhoneNotifier(app).post(NotificationRequest("undelivered-c", "Message not delivered", "", false, null, false))
        val shown = shadowOf(app.getSystemService(NotificationManager::class.java)).allNotifications.single()
        assertTrue(shadowOf(shown.contentIntent).savedIntent.getBooleanExtra(PhoneNotifier.ACTIVITY, false))
    }

    @Test
    fun aSkillAloneIsAskedForByItsName() {
        fun asks(vararg replaces: Boolean?) = ProposalView(
            "p", 1u, "pending", false,
            replaces.map { ProposalChangeView("Language", "", "", null, null, it?.let { ProposalSkillView("tidy", ".claude/skills/tidy/SKILL.md", it, emptyList()) }) },
            emptyList(), emptyList(),
        ).question
        assertEquals("Add the skill “tidy”?", asks(false))
        assertEquals("Change the skill “tidy”?", asks(true))
        assertEquals("Change your configuration?", asks(true, null))
    }
}
