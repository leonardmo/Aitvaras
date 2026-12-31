package app.aitvaras.android

import android.app.NotificationManager
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.lifecycle.Lifecycle
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.settings.NotificationsRefused
import app.aitvaras.android.ui.settings.SettingsScreen
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SettingsPatch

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

    /** Android goes on saying that the app may notify, and drops these all the same. */
    @Test
    fun onlyNeedsYouSwitchedOffIsSaidOnThisPhonesPage() {
        val app = compose.activity.application
        allowed(true)
        val core = SilentCore()
        val session = Session(core, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined))
        core.settings.onPatches(listOf(SettingsPatch.Reset(listOf(
            SettingRow("device.notifications", "Notifications", "", SettingsPage.DEVICE, "Notifications", SettingScope.THIS_DEVICE, SettingSensitivity.NORMAL, SettingControl.Toggle, "true", true),
        ))))
        val manager = app.getSystemService(NotificationManager::class.java)
        val needsYou = manager.notificationChannels.first { it.name == "Needs you" }
        needsYou.importance = NotificationManager.IMPORTANCE_NONE
        manager.createNotificationChannel(needsYou)
        compose.setContent { AitvarasTheme(dark = false) { CompositionLocalProvider(LocalDock provides DockState()) { SettingsScreen(session, "phone") } } }
        compose.onNodeWithText("“Needs you” is off in Android").assertExists()
    }

    @Test
    fun allowedNothingIsSaid() {
        allowed(true)
        compose.setContent { NotificationsRefused() }
        compose.onNodeWithText("Android doesn't allow notifications").assertDoesNotExist()
    }
}
