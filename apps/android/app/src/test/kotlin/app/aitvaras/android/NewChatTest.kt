package app.aitvaras.android

import app.aitvaras.android.session.NewChat
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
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

    /** projects.md, "New chats run on": not the first in the list, also while its folder is on its way or it is away. */
    @Test
    fun aProjectStartsOnTheDeviceItWasCreatedOn() {
        fun pick(folders: Set<String>, createdOn: String?, runsOn: NewChatsRunOn? = NewChatsRunOn.ThisDevice) =
            NewChat.preferred(listOf(server, mac), runsOn, Device::id, Device::online, createdOn, hasFolder = { it.id in folders })
        assertEquals("both have a folder", mac, pick(setOf("mac", "server"), "mac"))
        assertEquals("nobody has one yet", mac, pick(emptySet(), "mac"))
        assertEquals("its folder was taken away", server, pick(setOf("server"), "mac"))
        assertEquals("the setting comes first", server, pick(setOf("mac", "server"), "mac", NewChatsRunOn.Device("server")))
        assertEquals("an older project runs where its folder is", mac, pick(setOf("mac"), null))
        assertEquals("a device that is gone", server, pick(setOf("mac", "server"), "gone"))
    }

    @Test
    fun withNothingOnlineItStillNamesADevice() {
        assertEquals(mac, pick(listOf(mac), null))
        assertNull(pick(emptyList(), null))
    }

    /** Full access on Pi keeps the sandbox: another agent never gets it by a pick of its model. */
    @Test
    fun fullAccessDoesntGoAlongToAnotherAgent() {
        val full = NewChat.OwnMode().choose(ChatMode.AUTO, false, ChatAgent.PI, false).choose(ChatMode.FULL_ACCESS, true, ChatAgent.PI, false)
        assertEquals(ChatMode.FULL_ACCESS, full.mode(ChatAgent.PI))
        assertEquals(true, full.open(ChatAgent.PI))
        for (agent in listOf(ChatAgent.CLAUDE_CODE, ChatAgent.CODEX)) {
            assertEquals(ChatMode.AUTO, full.mode(agent))
            assertEquals(false, full.open(agent))
            // Nor does it come back with the first one.
            assertEquals(ChatMode.AUTO, full.on(agent).mode(ChatAgent.PI))
        }
        val outside = NewChat.OwnMode().choose(ChatMode.FULL_ACCESS, false, ChatAgent.CODEX, false)
        assertEquals(ChatMode.FULL_ACCESS, outside.mode(ChatAgent.CLAUDE_CODE))
        assertNull(outside.mode(ChatAgent.PI))
        assertEquals(ChatMode.ASK, NewChat.OwnMode().choose(ChatMode.ASK, false, ChatAgent.PI, false).mode(ChatAgent.CODEX))
    }
}
