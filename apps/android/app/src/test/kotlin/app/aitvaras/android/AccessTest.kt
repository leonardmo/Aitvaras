package app.aitvaras.android

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_ffi.NotificationRequest
import uniffi.aitvaras_viewmodels.AccessAsk
import uniffi.aitvaras_viewmodels.AccessRow
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.DevicesPatch

/** A device asks to use another one (devices-and-sign-in.md, "May use this device"). */
@RunWith(RobolectricTestRunner::class)
class AccessTest {
    private val app = RuntimeEnvironment.getApplication().also { shadowOf(it).grantPermissions(Manifest.permission.POST_NOTIFICATIONS) }
    private val shown = shadowOf(app.getSystemService(NotificationManager::class.java))
    private val phone = SilentCore()
    private val notifier = PhoneNotifier(app)
    private val session = Session(phone, notifier, SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })

    init {
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        online(DeviceLink.ONLINE)
    }

    private fun online(link: DeviceLink?) = phone.devices.onPatches(listOf(DevicesPatch.Reset(
        listOfNotNull(link?.let { DeviceRow("server", "Home server", true, it, null, false, null, true) }),
    )))

    private fun access(vararg rows: AccessRow) = phone.remote.details!!.onPatches(listOf(DevicePatch.Reset(DeviceDetails(
        "Home server", "1", DeviceUpdate.UpToDate, emptyList(), emptyList(), emptyList(), access = rows.toList(),
    ))))

    private fun row(id: String, ask: AccessAsk?, canAllow: Boolean = true) =
        AccessRow(id, id, allowed = false, canAllow = canAllow, code = "7KQM-X4TD", ask = ask)

    private fun titles() = shown.allNotifications.map { it.extras.getString(Notification.EXTRA_TITLE) }

    /** A pressed notification waits for the device; who went elsewhere meanwhile stays there. */
    @Test
    fun aNotificationOpensItsChatUnlessTheUserWentElsewhere() {
        online(null)
        session.openWhenKnown("server", "a")
        assertNull(session.chat)
        online(DeviceLink.ONLINE)
        assertEquals("a", session.chat?.id)
        online(null)
        session.openWhenKnown("server", "b")
        session.show(Place.Settings)
        online(DeviceLink.ONLINE)
        assertNull(session.chat)
        assertEquals(Place.Settings, session.place)
        online(null)
        session.openWhenKnown("server", "c")
        session.startNewChat()
        online(DeviceLink.ONLINE)
        assertNull(session.chat)
    }

    @Test
    fun onlyRequestsThatCanBeAnsweredHereAreShown() {
        access(row("laptop", AccessAsk.Waits(5uL)), row("tablet", AccessAsk.Waits(6uL), canAllow = false), row("mac", AccessAsk.CanAsk), row("old", null))
        assertEquals(listOf("laptop" to 5uL), session.accessAsks.map { it.row.device to it.askedMs })
        // What it said last is no request to answer while it can't be reached.
        online(DeviceLink.OFFLINE)
        assertEquals(emptyList<String>(), session.accessAsks.map { it.row.device })
    }

    @Test
    fun anAnswerAnywhereTakesTheNotificationAlong() {
        access(row("laptop", AccessAsk.Waits(5uL)), row("tablet", AccessAsk.Waits(6uL)))
        for (id in listOf("laptop", "tablet")) notifier.post(NotificationRequest("device-asks-server-$id", id, "", true, null, false))
        access(row("laptop", null), row("tablet", AccessAsk.Waits(6uL)))
        assertEquals(listOf("tablet"), titles())
        // Unpaired: nothing there can be answered any more.
        online(null)
        assertEquals(emptyList<String>(), titles())
    }

    /** Android ended the app while a notification stood, and the request ended meanwhile. */
    @Test
    fun theFirstPageAfterAStartTakesOldNotificationsAlong() {
        for (id in listOf("server-laptop", "server-tablet", "other-laptop")) notifier.post(NotificationRequest("device-asks-$id", id, "", true, null, false))
        access(row("laptop", null), row("tablet", AccessAsk.Waits(6uL)))
        assertEquals(setOf("server-tablet", "other-laptop"), titles().toSet())
    }

    @Test
    fun aPhoneIsCalledWhatItsUserCallsIt() {
        assertEquals("Alex's phone", systemName(" Alex's phone ", "maker", "X-100"))
        assertEquals("Maker X-100", systemName(null, "maker", "X-100"))
        assertEquals("Maker X", systemName("", "maker", "Maker X"))
    }
}
