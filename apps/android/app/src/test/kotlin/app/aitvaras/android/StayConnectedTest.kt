package app.aitvaras.android

import android.app.AlarmManager
import android.app.Notification
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import app.aitvaras.android.device.StayConnected
import app.aitvaras.android.device.StayConnectedAgain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ServiceController

@RunWith(RobolectricTestRunner::class)
class StayConnectedTest {
    private val app = RuntimeEnvironment.getApplication()
    private val alarms = shadowOf(app.getSystemService(AlarmManager::class.java))
    private var service: ServiceController<StayConnected>? = null

    private fun run(): Service = Robolectric.buildService(StayConnected::class.java).create().also { service = it }.startCommand(0, 1).get()

    private fun again(action: String?) = StayConnectedAgain().onReceive(app, Intent(action))

    @After
    fun end() {
        StayConnected.set(app, true)
        service?.destroy()
    }

    @Test
    fun itRunsWithAQuietNotificationAndLooksAgainByItself() {
        val shadow = shadowOf(run())
        assertEquals(ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE, service?.get()?.foregroundServiceType)
        assertEquals("Staying connected", shadow.lastForegroundNotification.extras.getString(Notification.EXTRA_TITLE))
        assertEquals(1, alarms.scheduledAlarms.size)
        // The alarm finds it running and only sets the next one.
        again(null)
        assertNull(shadowOf(app).nextStartedService)
        assertEquals(1, alarms.scheduledAlarms.size)
    }

    @Test
    fun itComesBackAfterARestartOnlyWhileSwitchedOn() {
        again(Intent.ACTION_BOOT_COMPLETED)
        assertNull("never switched on", shadowOf(app).nextStartedService)

        StayConnected.set(app, true)
        assertNotNull(shadowOf(app).nextStartedService)
        again(Intent.ACTION_MY_PACKAGE_REPLACED)
        assertEquals(StayConnected::class.java.name, shadowOf(app).nextStartedService.component?.className)

        StayConnected.set(app, false)
        again(Intent.ACTION_BOOT_COMPLETED)
        assertNull(shadowOf(app).nextStartedService)
    }

    @Test
    fun switchedOffItEndsAndLeavesNoAlarm() {
        val running = run()
        StayConnected.set(app, false)
        assertTrue(shadowOf(running).isStoppedBySelf)
        service?.destroy()
        service = null
        assertTrue(alarms.scheduledAlarms.isEmpty())
    }

    @Test
    fun switchedOffBeforeItStartedItEndsAtOnce() {
        StayConnected.set(app, true)
        StayConnected.set(app, false)
        val started = run()
        assertNotNull("Android insists on it", shadowOf(started).lastForegroundNotification)
        assertTrue(shadowOf(started).isStoppedBySelf)
    }
}
