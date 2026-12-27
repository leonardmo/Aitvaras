package app.aitvaras.android

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import app.aitvaras.android.device.PhoneNotifier
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_ffi.NotificationRequest

@RunWith(RobolectricTestRunner::class)
class PhoneNotifierTest {
    private val app = RuntimeEnvironment.getApplication().also { shadowOf(it).grantPermissions(Manifest.permission.POST_NOTIFICATIONS) }
    private val shown = shadowOf(app.getSystemService(NotificationManager::class.java))

    @Test
    fun aDeviceThatIsAnsweredElsewhereTakesItsNotificationAlong() {
        val notifier = PhoneNotifier(app)
        notifier.post(NotificationRequest("device-waiting-a", "“Laptop” waits for your OK", "Only if you just added it.", true, null, false))
        notifier.post(NotificationRequest("device-waiting-b", "“Tablet” waits for your OK", "Only if you just added it.", true, null, false))
        val locked = shown.allNotifications.first().publicVersion.extras.getString(Notification.EXTRA_TITLE)
        assertEquals("News from your devices", locked)
        notifier.withdrawWaiting("a")
        notifier.withdrawAsk("server", "a")
        assertEquals(listOf("“Tablet” waits for your OK"), shown.allNotifications.map { it.extras.getString(Notification.EXTRA_TITLE) })
    }
}
