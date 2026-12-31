package app.aitvaras.android

import android.app.NotificationManager
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.lifecycle.Lifecycle
import app.aitvaras.android.ui.settings.NotificationsRefused
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf

/** Settings says when Android keeps notifications back, and the row goes away once the user allowed them. */
@RunWith(RobolectricTestRunner::class)
class NotificationsRefusedTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private fun allowed(yes: Boolean) =
        shadowOf(compose.activity.getSystemService(NotificationManager::class.java)).setNotificationsEnabled(yes)

    @Test
    fun aNoIsShownUntilTheUserComesBackWithAYes() {
        allowed(false)
        compose.setContent { NotificationsRefused() }
        compose.onNodeWithText("Android doesn't allow notifications").assertExists()
        compose.onNodeWithText("Open settings").performClick()
        val opened = shadowOf(compose.activity).nextStartedActivity
        assertEquals(Settings.ACTION_APP_NOTIFICATION_SETTINGS, opened.action)
        assertEquals(compose.activity.packageName, opened.getStringExtra(Settings.EXTRA_APP_PACKAGE))
        compose.activityRule.scenario.moveToState(Lifecycle.State.STARTED)
        allowed(true)
        compose.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        compose.onNodeWithText("Android doesn't allow notifications").assertDoesNotExist()
    }

    @Test
    fun allowedNothingIsSaid() {
        allowed(true)
        compose.setContent { NotificationsRefused() }
        compose.onNodeWithText("Android doesn't allow notifications").assertDoesNotExist()
    }
}
