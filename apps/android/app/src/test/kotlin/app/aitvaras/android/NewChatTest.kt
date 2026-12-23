package app.aitvaras.android

import app.aitvaras.android.session.NewChat
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.aitvaras_viewmodels.NewChatsRunOn

class NewChatTest {
    private data class Device(val id: String, val online: Boolean)

    private val mac = Device("mac", false)
    private val server = Device("server", true)

    private fun pick(devices: List<Device>, runsOn: NewChatsRunOn?) = NewChat.preferred(devices, runsOn, Device::id, Device::online)

    @Test
    fun theProjectsOwnDeviceWinsEvenWhileItIsOffline() = assertEquals(mac, pick(listOf(server, mac), NewChatsRunOn.Device("mac")))

    @Test
    fun aProjectWithoutADeviceGoesWhereItCanStartNow() {
        assertEquals(server, pick(listOf(mac, server), null))
        assertEquals(server, pick(listOf(mac, server), NewChatsRunOn.ThisDevice))
        assertEquals(server, pick(listOf(mac, server), NewChatsRunOn.Device("gone")))
    }

    @Test
    fun withNothingOnlineItStillNamesADevice() {
        assertEquals(mac, pick(listOf(mac), null))
        assertNull(pick(emptyList(), null))
    }
}
